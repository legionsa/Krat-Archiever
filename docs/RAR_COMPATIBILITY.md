# RAR decoding without RARLAB code

Krat extracts RAR archives with [`rarchive`](https://crates.io/crates/rarchive) v0.1.2, a pure-Rust MIT-licensed archive reader. No C or C++ RAR code is linked, no `unrar`/`unrar_sys` wrapper is used, and RARLAB's UnRAR license (and the UnRAR restriction on building a RAR encoder) does not apply to reading. Krat does not include a native RAR encoder and hides RAR from GUI archive options by design; extraction remains available. When a licensed WinRAR/RAR CLI is installed (`rar` on PATH or `KRAT_RAR_BIN`), the optional CLI backend (`krat c --format rar`) can create `.rar` archives through that external tool (`-ma5`, `-m0`–`-m5`, optional `-hp` header-encrypted password). Passwords are passed as argv to that tool and may be visible in its process list.

## Supported RAR features

| Area | Supported in Krat via `rarchive` |
| :--- | :--- |
| RAR 1.5–4.x | Store and RAR methods 1–5 (LZ, PPMd, audio, standard RarVM filters, unpack versions 15/20/26/29/36), solid archives, volume sets, AES-128, stored links |
| RAR 5 / 7 | Store and compressed members (LZ/PPMd), solid streams, DELTA / E8 / E8E9 / ARM filters, AES-256 including encrypted headers, BLAKE2sp checksums, volume sets |
| Krat adapter | List, test, extract to staged files with CRC checks, bomb limits, Zip-Slip path checks, conflict policies (overwrite/skip/rename), bounded Quick Look preview including solid archives, safe relative symlink extraction with `--allow-symlinks`, password prompts and `WrongPassword`/`PasswordRequired` mapping |
| External creation | Optional external `rar` CLI backend (`-ma5`, levels m0–m5, `-hp` passwords, absolute source args, temp-archive atomic replace, cancellation/cleanup); no native encoder bundled |
| External fallback | When `rarchive` refuses RAR 1.3/1.4, custom RarVM programs, PKWARE strong encryption or RAR 7 dictionaries over 4 GB, Krat uses an installed licensed `rar` CLI (`rar lb` for names, `rar t` for test, `rar x` into a private `0700` temp dir followed by sanitized/conflict/bomb-guarded moves; `-p` passwords). Listing sizes are unknown (0) in fallback mode. Without the tool these archives are refused with the member/reason. |
| Not supported natively | RAR 1.3/1.4, RAR 1.5/2.0 encryption, custom RarVM programs, PKWARE strong encryption, RAR 7 dictionaries over 4 GB (all require the external RAR CLI fallback) |

When an archive contains a member outside the supported set, `Archive::unsupported()` names that member and the reason before decoding; Krat lists the other members, marks the unsupported entry and returns a clear error if it is selected for extraction.

## Why not use UnRAR, unrar-free, libarchive or 7-Zip RAR code?

* **RARLAB UnRAR / `unrar_sys`:** non-OSI license and UnRAR restriction; avoid in an MIT/Apache-2.0 project. Also C/C++ FFI.
* **7-Zip RAR decoder:** carries the UnRAR restriction; same licensing concern.
* **unrar-free:** GPL-2.0, incompatible with dual MIT/Apache-2.0 distribution and not portable as a library on Windows/macOS.
* **libarchive / `bsdtar`:** BSD-2-Clause, but system availability varies (not guaranteed on Windows, older Linux, or bundled apps) and calling an external binary would add command/path-handling attack surface and temp staging. Krat stays in-process and cross-platform with `rarchive`.

If a legacy RAR file falls outside `rarchive` coverage, use the original RAR archive tool separately; Krat refuses it cleanly without touching the destination.

## Verification status and fixtures

* Synthetic RAR 1.5/4.x stored archives and symlink entries are tested in `crates/krat-formats/tests/formats.rs` (list/test/extract/preview/allow-symlinks/conflict policies).
* Encrypted RAR and compressed methods 1–5 / RAR5 are implemented by `rarchive` and reported by method label, but real WinRAR-generated fixtures are not bundled in this repository. To verify a local build, extract such archives and compare CRCs; `rarchive`'s own test corpus (WinRAR-generated) is the recommended external fixture set.
* If you have a RAR file that Krat refuses, the member name and `rarchive` reason in the error/warning identify the exact unsupported feature.
