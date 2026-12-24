# Fuzzing — Krat Archiver

This is a standalone `cargo-fuzz` crate, deliberately excluded from the parent
workspace (`[workspace]` is empty in `fuzz/Cargo.toml`). It depends on
`krat-core`, `krat-formats`, and `krat-paq6` via relative path dependencies.

## Targets

- `fuzz_sniff` — feeds arbitrary bytes to `krat_core::sniff` via a temp file.
- `fuzz_open_archive` — writes bytes to a temp file (capped at 1 MiB), calls
  `krat_formats::list_archive`, and for ZIP/7z archives calls
  `preview_entry` on the first entry.
- `fuzz_legacy_paq6` — constructs `LegacyPaq6Decoder` with memory preset
  `0..=6` and decodes up to 64 KiB.

## Run

```bash
# From the fuzz crate directory:
cd fuzz

cargo install cargo-fuzz

cargo fuzz run fuzz_sniff -- -max_total_time=60
cargo fuzz run fuzz_open_archive -- -max_total_time=60
cargo fuzz run fuzz_legacy_paq6 -- -max_total_time=60
```

Corpora are stored under `fuzz/corpus/<target>/` and can be seeded with valid
archive samples for better coverage.

## Deterministic smoke test (no fuzz engine required)

`crates/krat-formats/tests/fuzz_smoke.rs` runs a seeded, pseudo-random
mutation smoke test (~200 inputs) through `sniff`, `list_archive`, and
`preview_entry`, asserting no panics and completion under 5 seconds:

```bash
CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test -p krat-formats --test fuzz_smoke
```
