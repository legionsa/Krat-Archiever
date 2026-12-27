# KGB v3 Container Format

Magic: `KRATKGB\x03` (8 bytes). All integers little-endian.

## Header
- `magic[8]` = `KRATKGB\x03`
- `flags u8` (bit0 = encrypted)
- `mem_level u8`
- `codec_profile u8` (0 or 1)
- `block_size_log u8` (block size = 1 << log)
- `recovery_blocks u8` (0..=4)
- `reserved u16` (must be 0)
- `entry_count u32`
- `block_count u32`
- `total_uncompressed u64`
- optional `salt[16] + nonce_base[16]` when encrypted
- entries (same encoding as v1/v2: kind u8, path string, symlink target string, mtime i64, file size u64 + crc32 u32)
- 16-byte truncated SHA-256 of everything before it

## Block index
Immediately after the header: `block_count` entries of 24 bytes each:
- `offset u64` (absolute file offset of the stored block)
- `comp_len u32` (stored byte length on disk, including AEAD tag when encrypted)
- `raw_len u32` (uncompressed block length)
- `crc32 u32` (CRC-32 of the raw block data)
- `flags u32` (bit0 = stored raw, bit1 = encrypted)

Offsets are validated to be strictly sequential and within the file.

## Data blocks
The solid stream is split into independent blocks of `1 << block_size_log` bytes (last block shorter). Each block is compressed in parallel with rayon using `CmEncoder::new_profile` at the chosen level/profile, or stored raw when compression does not shrink it. Each block carries its own CRC-32.

## Recovery
`recovery_blocks` parity blocks are appended after the data blocks, one stripe of up to 255 data blocks each. Parity uses Reed-Solomon over GF(256) (polynomial 0x11d, generator 2): with `r` parity blocks, any `r` erased blocks within a stripe are reconstructed. `recovery_blocks == 1` reduces to a plain XOR parity block. On read, a block failing CRC or authentication is treated as an erasure and reconstructed from parity, then CRC-verified; if too many blocks are lost in one stripe or the parity is unavailable, the archive is reported as unrecoverable.

## Encryption (optional)
Per-block XChaCha20-Poly1305. Key derived via Argon2id from the password and header salt. Nonce = `nonce_base[16] || block_index u64 LE`. AAD = `header_hash[16] || block_index u64 LE || raw_len u64 LE`. Parity blocks are encrypted with the same key using block indices after the data blocks.

## Limitations
- Block data is held in memory during read/write (whole archive image), so very large archives use memory proportional to archive size.
- Reed-Solomon operates per stripe of at most 255 blocks; archives with more than 255 blocks per stripe are split into independent stripes.
- On-disk parity blocks are padded to the largest stored block length in the archive.
