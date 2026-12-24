# `kgb-rs`

A modern, memory-safe Rust successor to **KGB Archiver**.

`kgb-rs` combines legacy **`.kgb` (PAQ6)** compatibility and **`.zpaq`** extreme context-mixing compression with everyday **`.zip`**, **`.7z`**, and read-only **`.rar`** support—all wrapped with upfront entropy/RAM forecasting and strict extraction security guards.

> **Status:** Design / Early Development. See [`PRD.md`](./PRD.md) for full product requirements, crate selection, and build roadmap.

---

## Features (Planned & Target)

* **Multi-format archive support:**
  * **`.zip`** — Read, list, test, extract, create (ZIP64, AES, ZipCrypto)
  * **`.7z`** — Read, list, test, extract, create (LZMA, LZMA2, PPMd, BCJ/BCJ2, AES-256)
  * **`.rar`** — Read, list, test, extract (RAR 1.5–5.x, solid streams, AES-256) *(read-only; proprietary encoder)*
  * **`.kgb`** — Legacy PAQ6 (`-m0` to `-m9`) read, test, extract, create
  * **`.zpaq`** — Optional extreme-compression tier (`--features zpaq`)
* **Upfront Compressibility Analyzer (`kgb analyze`):** Computes order-0/order-1 entropy, deduplication estimate, and exact peak RAM required to *both* compress and extract before you wait hours.
* **Security-first extraction:** Blocks Zip Slip (`..` / absolute paths), enforces configurable decompression-bomb limits, rejects unsafe symlinks by default, and checks passwords before writing junk files.
* **Safe by default:** `#![forbid(unsafe_code)]` across core, PAQ6, and container routing crates.

---

## Prerequisites

* **Rust** (stable toolchain via [`rustup`](https://rustup.rs/)): `rustc >= 1.80`
* **C++ build toolchain** *(only if enabling the optional `--features zpaq` flag wrapping `libzpaq`)*:
  * **Linux:** `build-essential` (`g++`)
  * **macOS:** Xcode Command Line Tools (`xcode-select --install`)
  * **Windows:** MSVC Build Tools (Visual Studio Build Tools)
* **Node.js + Tauri 2 CLI** *(only for building `apps/kgb-gui`)*

---

## Getting Started / Build Instructions

Clone the repository and build the workspace:

```bash
git clone https://github.com/your-username/kgb-rs.git
cd kgb-rs

# Build the CLI (pure Rust, no C++ dependencies required)
cargo build --release --bin kgb

# Optional: include ZPAQ extreme-compression support via zpaq_rs
cargo build --release --bin kgb --features zpaq
```

Run tests and security/license checks:

```bash
# Run unit & round-trip corpus tests
cargo test --workspace

# Audit dependencies for vulnerabilities and license compatibility
cargo install cargo-deny --locked
cargo deny check
```

---

## CLI Usage Examples

```bash
# 1. Analyze a file or folder before compressing (entropy, dedup, peak RAM estimate)
kgb analyze ./backup-folder

# 2. List contents of any supported archive (.zip, .7z, .rar, .kgb, .zpaq)
kgb l archive.rar

# 3. Test archive integrity without extracting to disk
kgb t archive.7z

# 4. Extract safely (Zip Slip & decompression-bomb guards enabled by default)
kgb x archive.kgb -o ./output

# 5. Create archives using plain-language presets or explicit formats
kgb c ./logs --preset compatible -o logs.zip     # Fast .zip (Deflate)
kgb c ./logs --preset balanced   -o logs.7z      # Solid .7z (LZMA2)
kgb c ./logs --preset extreme    -o logs.zpaq    # Modern context mixing
kgb c ./logs --preset legacy-kgb -o logs.kgb     # Legacy PAQ6 compatibility
```

> **Note on `.rar` creation:** Native `.rar` creation is intentionally not supported because the RAR compression algorithm is proprietary.

---

## Project Structure

```text
kgb-rs/
├── Cargo.toml
├── PRD.md                 # Full Product Requirements Document
├── README.md
├── crates/
│   ├── kgb-core/          # Unified traits, magic-byte sniffing, security guards, entropy/RAM estimator
│   ├── kgb-paq6/          # Clean-room Rust PAQ6 encoder/decoder + .kgb framing
│   ├── kgb-formats/       # Feature-gated adapters: zip, sevenz, rarchive, optional zpaq_rs
│   └── kgb-cli/           # CLI binary (`kgb`)
└── apps/
    └── kgb-gui/           # Tauri 2 desktop application
```

---

## License Information

Unless explicitly noted otherwise, `kgb-rs` is intended to be **dual-licensed** under either of:

* **MIT License** ([`LICENSE-MIT`](./LICENSE-MIT) or <https://opensource.org/licenses/MIT>)
* **Apache License, Version 2.0** ([`LICENSE-APACHE`](./LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)

at your option.

### Important Third-Party & Historical License Notes

Please keep the following legal boundaries in mind when contributing or distributing binaries:

1. **Clean-Room vs. Legacy KGB Archiver (`GPL-2.0`):**
   * The original **KGB Archiver** (Tomasz Pawlak, 2006–2013) is licensed under **`GPL-2.0-only`**.
   * The community GitHub fork **`FS-make-simple/kgb`** is licensed under **`GPL-2.0-or-later`**.
   * **Do not copy C++ source code** from either repository into `kgb-rs` if you wish to keep `MIT OR Apache-2.0` licensing. Any `.kgb`/PAQ6 code in `kgb-paq6` must be a clean-room implementation. (If you choose to fork and reuse C++ code from `FS-make-simple/kgb` directly, your resulting project must be distributed under `GPL-2.0-or-later`.)

2. **RAR Format & Avoiding the `UnRAR` License Trap:**
   * RARLAB's `UnRAR` source license is **non-OSI** and explicitly forbids using UnRAR code to re-create a RAR compressor—and conflicts with GPL distribution rules.
   * `kgb-rs` uses **`rarchive`** (pure Rust, **MIT** licensed) for read/extract `.rar` support instead of `unrar` / `unrar_sys`.
   * Creating `.rar` files is **not** implemented natively.

3. **Dependency Licensing Summary:**
   * `zip` (`zip-rs/zip2`): **MIT** (pin **$\ge$ v9.0.0** for `RUSTSEC-2026-0548` fix)
   * `rarchive`: **MIT**
   * `sevenz-rust2` / `sevenz-turbo`: Pure Rust — verify exact license version in `Cargo.lock` prior to release
   * `zpaq_rs` *(optional feature)*: Wrapper is **CC0-1.0**; statically links C++ `libzpaq` (review upstream `zpaq/COPYING` when shipping binaries with `--features zpaq`)

### Contributions

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in `kgb-rs` shall be dual-licensed as `MIT OR Apache-2.0` without any additional terms or conditions.