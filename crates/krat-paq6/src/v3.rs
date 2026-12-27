use std::collections::BTreeMap;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rayon::prelude::*;

use krat_core::{
    collect_sources, create_symlink, prepare_output_path, resolve_conflict_target,
    sanitize_entry_path, system_time_to_unix, validate_symlink_target, ArchiveInfo, BombGuard,
    CancelToken, CreateOptions, CreateReport, ExtractOptions, ExtractReport, Format, KratError,
    ProgressReporter, ProgressSink, Result, SecurityLimits, StagedFile, TestReport,
};

use crate::codec::{CmDecoder, CmEncoder};
use crate::container::{self, read_string, write_string, KgbEntry, KgbEntryKind, MAX_ENTRIES};
use crate::crypto::{decrypt_block, derive_key, encrypt_block, random_16, sha256_16};

pub const KGB_MAGIC_V3: &[u8; 8] = b"KRATKGB\x03";

const INDEX_ENTRY_LEN: usize = 24;
const STRIPE_BLOCKS: usize = 255;
const MAX_RECOVERY_BLOCKS: u8 = 4;
const BLOCK_SIZE_LOG_MIN: u8 = 1;
const BLOCK_SIZE_LOG_MAX: u8 = 30;
const AEAD_TAG_LEN: usize = 16;

const FLAG_RAW: u32 = 1;
const FLAG_ENCRYPTED: u32 = 2;

/// Options for KGB v3 archives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KgbV3Options {
    /// Log2 of the block size. Default 20 (1 MiB). Small values are allowed for tests.
    pub block_size_log: u8,
    /// Number of parity (recovery) blocks per stripe of up to 255 data blocks (0..=4).
    pub recovery_blocks: u8,
    /// Context-mixing level (0..=9).
    pub level: u8,
    /// KGB codec profile (1 = v2 profile).
    pub profile: u8,
}

impl Default for KgbV3Options {
    fn default() -> Self {
        Self {
            block_size_log: 20,
            recovery_blocks: 0,
            level: 1,
            profile: 1,
        }
    }
}

#[derive(Debug, Clone)]
pub struct KgbV3Header {
    pub mem_level: u8,
    pub codec_profile: u8,
    pub encrypted: bool,
    pub block_size_log: u8,
    pub recovery_blocks: u8,
    pub entries: Vec<KgbEntry>,
    pub block_count: u32,
    pub total_uncompressed: u64,
    pub salt: Option<[u8; 16]>,
    pub nonce_base: Option<[u8; 16]>,
    pub header_hash: [u8; 16],
    pub header_len: u64,
}

impl KgbV3Header {
    pub fn block_size(&self) -> u64 {
        1u64 << self.block_size_log
    }

    pub fn to_common(&self) -> container::KgbHeader {
        container::KgbHeader {
            mem_level: self.mem_level,
            codec_profile: self.codec_profile,
            encrypted: self.encrypted,
            entries: self.entries.clone(),
            total_uncompressed: self.total_uncompressed,
            salt: self.salt,
            nonce_base: self.nonce_base,
            header_hash: self.header_hash,
            header_len: self.header_len,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct KgbV3BlockIndex {
    pub offset: u64,
    pub comp_len: u32,
    pub raw_len: u32,
    pub crc32: u32,
    pub flags: u32,
}

impl KgbV3BlockIndex {
    fn stored_len(&self) -> usize {
        self.comp_len as usize
            - if self.flags & FLAG_ENCRYPTED != 0 {
                AEAD_TAG_LEN
            } else {
                0
            }
    }
}

struct BlockPayload {
    stored: Vec<u8>,
    flags: u32,
    crc32: u32,
    raw_len: usize,
}

pub struct KgbV3Reader {
    path: PathBuf,
    bytes: Vec<u8>,
    header: KgbV3Header,
    index: Vec<KgbV3BlockIndex>,
    password: Option<String>,
    key: Option<[u8; 32]>,
    data_end: u64,
    parity_ondisk: usize,
}

impl KgbV3Reader {
    pub fn open(path: impl AsRef<Path>, password: Option<String>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let bytes = fs::read(&path)?;
        let archive_size = bytes.len() as u64;
        let mut cursor = Cursor::new(&bytes[..]);
        let mut magic = [0u8; 8];
        cursor.read_exact(&mut magic).map_err(|_| eof())?;
        if &magic != KGB_MAGIC_V3 {
            return Err(KratError::InvalidArchive(
                "not a KGB v3 archive (bad magic)".into(),
            ));
        }
        let flags = read_u8(&mut cursor)?;
        if flags & !0x01 != 0 {
            return Err(KratError::UnsupportedFeature(format!(
                "unknown KGB v3 header flags 0x{flags:02x}"
            )));
        }
        let encrypted = flags & 0x01 != 0;
        let mem_level = read_u8(&mut cursor)?;
        if mem_level > 9 {
            return Err(KratError::InvalidArchive(format!(
                "invalid KGB v3 memory level -m{mem_level}"
            )));
        }
        let codec_profile = read_u8(&mut cursor)?;
        if codec_profile > 1 {
            return Err(KratError::UnsupportedFeature(format!(
                "unsupported KGB v3 codec profile {codec_profile}"
            )));
        }
        let block_size_log = read_u8(&mut cursor)?;
        if !(BLOCK_SIZE_LOG_MIN..=BLOCK_SIZE_LOG_MAX).contains(&block_size_log) {
            return Err(KratError::InvalidArchive(format!(
                "invalid KGB v3 block size log {block_size_log}"
            )));
        }
        let recovery_blocks = read_u8(&mut cursor)?;
        if recovery_blocks > MAX_RECOVERY_BLOCKS {
            return Err(KratError::InvalidArchive(format!(
                "invalid KGB v3 recovery block count {recovery_blocks} (maximum {MAX_RECOVERY_BLOCKS})"
            )));
        }
        let reserved = read_u16(&mut cursor)?;
        if reserved != 0 {
            return Err(KratError::InvalidArchive(
                "KGB v3 header reserved field is non-zero".into(),
            ));
        }
        let entry_count = read_u32(&mut cursor)? as usize;
        if entry_count > MAX_ENTRIES {
            return Err(KratError::InvalidArchive(format!(
                "header declares {entry_count} entries, above the sanity limit of {MAX_ENTRIES}"
            )));
        }
        let block_count = read_u32(&mut cursor)?;
        let total_uncompressed = read_u64(&mut cursor)?;
        let (salt, nonce_base) = if encrypted {
            let mut s = [0u8; 16];
            let mut n = [0u8; 16];
            cursor.read_exact(&mut s).map_err(|_| eof())?;
            cursor.read_exact(&mut n).map_err(|_| eof())?;
            (Some(s), Some(n))
        } else {
            (None, None)
        };
        let mut entries = Vec::with_capacity(entry_count.min(65_536));
        let mut total = 0u64;
        for _ in 0..entry_count {
            let mut kind_buf = [0u8; 1];
            cursor.read_exact(&mut kind_buf).map_err(|_| eof())?;
            let kind = match kind_buf[0] {
                0 => KgbEntryKind::File,
                1 => KgbEntryKind::Dir,
                2 => KgbEntryKind::Symlink,
                other => {
                    return Err(KratError::InvalidArchive(format!(
                        "unknown KGB v3 entry kind {other}"
                    )));
                }
            };
            let path = read_string(&mut cursor)?;
            let target = if kind == KgbEntryKind::Symlink {
                Some(read_string(&mut cursor)?)
            } else {
                None
            };
            let mut mtime_buf = [0u8; 8];
            cursor.read_exact(&mut mtime_buf).map_err(|_| eof())?;
            let mtime = i64::from_le_bytes(mtime_buf);
            let (size, crc32) = if kind == KgbEntryKind::File {
                let mut size_buf = [0u8; 8];
                let mut crc_buf = [0u8; 4];
                cursor.read_exact(&mut size_buf).map_err(|_| eof())?;
                cursor.read_exact(&mut crc_buf).map_err(|_| eof())?;
                (u64::from_le_bytes(size_buf), u32::from_le_bytes(crc_buf))
            } else {
                (0, 0)
            };
            total = total
                .checked_add(size)
                .ok_or_else(|| KratError::InvalidArchive("declared size overflow".into()))?;
            entries.push(KgbEntry {
                path,
                kind,
                size,
                crc32,
                mtime,
                target,
            });
        }
        if total != total_uncompressed {
            return Err(KratError::InvalidArchive(
                "entry sizes do not sum to total_uncompressed".into(),
            ));
        }
        let header_end = cursor.position() as usize;
        let mut stored_hash = [0u8; 16];
        cursor.read_exact(&mut stored_hash).map_err(|_| eof())?;
        let computed = sha256_16(&bytes[..header_end]);
        if computed != stored_hash {
            return Err(KratError::InvalidArchive(
                "KGB v3 header checksum mismatch (corrupted or tampered header)".into(),
            ));
        }
        let header_len = (header_end + 16) as u64;

        let block_size = 1u64 << block_size_log;
        let expected_block_count = if total_uncompressed == 0 {
            0
        } else {
            total_uncompressed.div_ceil(block_size)
        };
        if block_count != expected_block_count as u32 {
            return Err(KratError::InvalidArchive(format!(
                "header declares {block_count} blocks but the solid stream requires {}",
                expected_block_count
            )));
        }

        let index_start = header_len as usize;
        let index_len = block_count as usize * INDEX_ENTRY_LEN;
        if index_start + index_len > bytes.len() {
            return Err(KratError::InvalidArchive(
                "KGB v3 block index extends beyond end of file".into(),
            ));
        }
        let mut index = Vec::with_capacity(block_count as usize);
        let mut offset = header_len + index_len as u64;
        let mut sum_raw = 0u64;
        for i in 0..block_count as usize {
            let base = index_start + i * INDEX_ENTRY_LEN;
            let idx = KgbV3BlockIndex {
                offset: read_u64_at(&bytes, base)?,
                comp_len: read_u32_at(&bytes, base + 8)?,
                raw_len: read_u32_at(&bytes, base + 12)?,
                crc32: read_u32_at(&bytes, base + 16)?,
                flags: read_u32_at(&bytes, base + 20)?,
            };
            if idx.offset != offset {
                return Err(KratError::InvalidArchive(format!(
                    "KGB v3 block {i} offset {} is out of order (expected {offset})",
                    idx.offset
                )));
            }
            if idx.offset + idx.comp_len as u64 > archive_size {
                return Err(KratError::InvalidArchive(format!(
                    "KGB v3 block {i} extends beyond end of file"
                )));
            }
            if idx.raw_len == 0 || idx.raw_len as u64 > block_size {
                return Err(KratError::InvalidArchive(format!(
                    "KGB v3 block {i} has invalid raw length {}",
                    idx.raw_len
                )));
            }
            if encrypted {
                if idx.flags & FLAG_ENCRYPTED == 0 {
                    return Err(KratError::InvalidArchive(format!(
                        "KGB v3 block {i} is not marked encrypted"
                    )));
                }
                if idx.comp_len < AEAD_TAG_LEN as u32 + 1 {
                    return Err(KratError::InvalidArchive(format!(
                        "KGB v3 block {i} ciphertext too short"
                    )));
                }
            } else if idx.flags & FLAG_ENCRYPTED != 0 {
                return Err(KratError::InvalidArchive(format!(
                    "KGB v3 block {i} is marked encrypted but the archive is not"
                )));
            }
            if idx.comp_len < 1 {
                return Err(KratError::InvalidArchive(format!(
                    "KGB v3 block {i} has empty compressed payload"
                )));
            }
            sum_raw += idx.raw_len as u64;
            offset += idx.comp_len as u64;
            index.push(idx);
        }
        if sum_raw != total_uncompressed {
            return Err(KratError::InvalidArchive(
                "block raw lengths do not sum to total_uncompressed".into(),
            ));
        }

        let stripes = block_count.div_ceil(STRIPE_BLOCKS as u32) as usize;
        let p_len = index.iter().map(|idx| idx.stored_len()).max().unwrap_or(0);
        let parity_ondisk = p_len + if encrypted { AEAD_TAG_LEN } else { 0 };
        let region_len = stripes * recovery_blocks as usize * parity_ondisk;
        let data_end = offset;
        if data_end + region_len as u64 > archive_size {
            return Err(KratError::InvalidArchive(
                "KGB v3 parity region extends beyond end of file".into(),
            ));
        }
        if data_end + region_len as u64 != archive_size {
            return Err(KratError::InvalidArchive(
                "KGB v3 archive has trailing bytes after the parity region".into(),
            ));
        }

        Ok(Self {
            path,
            bytes,
            header: KgbV3Header {
                mem_level,
                codec_profile,
                encrypted,
                block_size_log,
                recovery_blocks,
                entries,
                block_count,
                total_uncompressed,
                salt,
                nonce_base,
                header_hash: computed,
                header_len,
            },
            index,
            password: password.filter(|p| !p.is_empty()),
            key: None,
            data_end,
            parity_ondisk,
        })
    }

    pub fn header(&self) -> &KgbV3Header {
        &self.header
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn key(&mut self) -> Result<Option<[u8; 32]>> {
        if !self.header.encrypted {
            return Ok(None);
        }
        if self.key.is_none() {
            let password = self
                .password
                .as_deref()
                .ok_or(KratError::PasswordRequired)?;
            let salt = self
                .header
                .salt
                .ok_or_else(|| KratError::InvalidArchive("encrypted header has no salt".into()))?;
            self.key = Some(derive_key(password, &salt)?);
        }
        Ok(self.key)
    }

    fn read_stored_block(&mut self, i: usize) -> Result<Vec<u8>> {
        let idx = self.index[i];
        let ct =
            self.bytes[idx.offset as usize..(idx.offset + idx.comp_len as u64) as usize].to_vec();
        match self.key()? {
            Some(key) => decrypt_block(
                &key,
                &self.header.nonce_base.ok_or_else(|| {
                    KratError::InvalidArchive("encrypted header has no nonce".into())
                })?,
                &self.header.header_hash,
                i as u64,
                idx.raw_len as u64,
                &ct,
            ),
            None => Ok(ct),
        }
    }

    fn read_block(&mut self, i: usize) -> Result<Vec<u8>> {
        let idx = self.index[i];
        let stored = self.read_stored_block(i)?;
        let data = if idx.flags & FLAG_RAW != 0 {
            stored
        } else {
            let mut out = vec![0u8; idx.raw_len as usize];
            CmDecoder::new_profile(
                &stored[..],
                self.header.mem_level,
                self.header.codec_profile,
            )?
            .decompress(&mut out)?;
            out
        };
        if data.len() != idx.raw_len as usize {
            return Err(KratError::InvalidArchive(format!(
                "block {i} decompressed to {} bytes, expected {}",
                data.len(),
                idx.raw_len
            )));
        }
        Ok(data)
    }

    fn verify_block(&mut self, i: usize) -> Result<Vec<u8>> {
        let data = self.read_block(i)?;
        let crc = crc32fast::hash(&data);
        let idx = &self.index[i];
        if crc != idx.crc32 {
            return Err(KratError::InvalidArchive(format!(
                "block {i} CRC-32 mismatch (expected {:08x})",
                idx.crc32
            )));
        }
        Ok(data)
    }

    fn read_solid_range(&mut self, start: u64, len: u64, cancel: &CancelToken) -> Result<Vec<u8>> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let block_size = self.header.block_size();
        let first = (start / block_size) as usize;
        let last = ((start + len - 1) / block_size) as usize;
        let mut blocks: Vec<Vec<u8>> = Vec::with_capacity(last - first + 1);
        let mut bad: Vec<usize> = Vec::new();
        let mut saw_wrong_password = false;
        for i in first..=last {
            cancel.check()?;
            match self.verify_block(i) {
                Ok(data) => blocks.push(data),
                Err(KratError::PasswordRequired) => return Err(KratError::PasswordRequired),
                Err(KratError::WrongPassword) => {
                    saw_wrong_password = true;
                    blocks.push(Vec::new());
                    bad.push(i);
                }
                Err(_) => {
                    blocks.push(Vec::new());
                    bad.push(i);
                }
            }
        }
        if !bad.is_empty() {
            let recovered = match self.recover_blocks(&bad) {
                Ok(recovered) => recovered,
                Err(err) => {
                    if saw_wrong_password {
                        return Err(KratError::WrongPassword);
                    }
                    return Err(err);
                }
            };
            let mut pos_by_block = BTreeMap::new();
            for &i in &bad {
                pos_by_block.insert(i, i - first);
            }
            for (gi, data) in recovered {
                let pos = pos_by_block[&gi];
                blocks[pos] = data;
            }
            for (pos, &i) in bad.iter().enumerate() {
                if blocks[pos].is_empty() {
                    if saw_wrong_password {
                        return Err(KratError::WrongPassword);
                    }
                    return Err(KratError::InvalidArchive(format!(
                        "block {i} is corrupted and could not be recovered"
                    )));
                }
            }
        }
        let mut solid = Vec::new();
        for data in blocks {
            solid.extend_from_slice(&data);
        }
        let skip = (start % block_size) as usize;
        Ok(solid[skip..skip + len as usize].to_vec())
    }

    /// Reconstruct corrupted blocks from parity. Returned blocks are CRC-verified raw data.
    fn recover_blocks(&mut self, bad: &[usize]) -> Result<Vec<(usize, Vec<u8>)>> {
        if self.header.recovery_blocks == 0 {
            return Err(KratError::InvalidArchive(
                "corrupted block detected but no recovery blocks were stored".into(),
            ));
        }
        let r = self.header.recovery_blocks as usize;
        let block_count = self.header.block_count as usize;
        let p_len = self
            .index
            .iter()
            .map(|idx| idx.stored_len())
            .max()
            .unwrap_or(0);
        let key = self.key()?;
        let gf = recovery::Gf256::new();

        let mut by_stripe: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &i in bad {
            by_stripe.entry(i / STRIPE_BLOCKS).or_default().push(i);
        }
        let mut out: Vec<(usize, Vec<u8>)> = Vec::new();
        for (stripe, erased) in by_stripe {
            if erased.len() > r {
                return Err(KratError::InvalidArchive(format!(
                    "stripe {stripe} has {} corrupted blocks but only {} recovery blocks are stored; data is unrecoverable",
                    erased.len(), r
                )));
            }
            let s0 = stripe * STRIPE_BLOCKS;
            let n = (block_count - s0).min(STRIPE_BLOCKS);
            let mut surviving: Vec<(usize, Vec<u8>)> = Vec::new();
            for p in 0..n {
                let gi = s0 + p;
                if bad.contains(&gi) {
                    continue;
                }
                surviving.push((p, self.read_stored_block(gi)?));
            }
            let mut parities: Vec<Vec<u8>> = Vec::with_capacity(r);
            for j in 0..r {
                let gi = block_count + stripe * r + j;
                let offset = self.data_end + (gi - block_count) as u64 * self.parity_ondisk as u64;
                let ct =
                    &self.bytes[offset as usize..(offset + self.parity_ondisk as u64) as usize];
                let stored = match key {
                    Some(key) => decrypt_block(
                        &key,
                        &self.header.nonce_base.ok_or_else(|| {
                            KratError::InvalidArchive("encrypted header has no nonce".into())
                        })?,
                        &self.header.header_hash,
                        gi as u64,
                        p_len as u64,
                        ct,
                    )?,
                    None => ct.to_vec(),
                };
                parities.push(stored);
            }
            let parities_refs: Vec<&[u8]> = parities.iter().map(|v| v.as_slice()).collect();
            let surviving_refs: Vec<(usize, &[u8])> =
                surviving.iter().map(|(p, b)| (*p, b.as_slice())).collect();
            let erased_positions: Vec<usize> = erased.iter().map(|gi| gi - s0).collect();
            let recovered_padded = recovery::recover_stripe(
                &gf,
                &surviving_refs,
                &parities_refs,
                &erased_positions,
                p_len,
            )?;
            for (e_pos, padded) in erased.iter().zip(recovered_padded) {
                let gi = s0 + e_pos;
                let idx = &self.index[gi];
                let stored_len = idx.stored_len();
                let stored = &padded[..stored_len];
                let raw = if idx.flags & FLAG_RAW != 0 {
                    stored.to_vec()
                } else {
                    let mut out = vec![0u8; idx.raw_len as usize];
                    CmDecoder::new_profile(
                        stored,
                        self.header.mem_level,
                        self.header.codec_profile,
                    )?
                    .decompress(&mut out)?;
                    out
                };
                if raw.len() != idx.raw_len as usize {
                    return Err(KratError::InvalidArchive(format!(
                        "block {gi} recovered to wrong length"
                    )));
                }
                let crc = crc32fast::hash(&raw);
                if crc != idx.crc32 {
                    return Err(KratError::InvalidArchive(format!(
                        "block {gi} failed CRC-32 check even after parity recovery"
                    )));
                }
                out.push((gi, raw));
            }
        }
        Ok(out)
    }

    pub fn info(&self, path: PathBuf, archive_size: u64) -> ArchiveInfo {
        let entries = self
            .header
            .entries
            .iter()
            .map(|e| {
                let mut meta = e.to_meta(self.header.mem_level);
                meta.encrypted = self.header.encrypted;
                meta
            })
            .collect();
        ArchiveInfo {
            format: Format::Kgb,
            format_label: "KGB · Krat v3".into(),
            path: path.display().to_string(),
            archive_size,
            entries,
            total_size: self.header.total_uncompressed,
            total_compressed: Some(archive_size),
            encrypted: self.header.encrypted,
            solid: true,
            comment: None,
            warnings: Vec::new(),
        }
    }

    pub fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        let started = Instant::now();
        cancel.check()?;
        let entries = self.header.entries.clone();
        let mem_level = self.header.mem_level;
        let selection: Option<HashSet<&str>> = options
            .selection
            .as_ref()
            .map(|names| names.iter().map(String::as_str).collect());
        let wants = |name: &str| match &selection {
            Some(set) => set.contains(name),
            None => true,
        };
        let mut warnings: Vec<String> = Vec::new();

        let mut guard = BombGuard::new(options.limits.clone());
        for entry in &entries {
            sanitize_entry_path(&entry.path).map_err(|e| match e {
                KratError::UnsafePath(msg) => {
                    KratError::UnsafePath(format!("entry '{}': {msg}", entry.path))
                }
                other => other,
            })?;
            guard.check_entry(&entry.to_meta(mem_level))?;
            if entry.kind == KgbEntryKind::Symlink {
                let target = entry.target.as_deref().ok_or_else(|| {
                    KratError::InvalidArchive(format!("symlink '{}' has no target", entry.path))
                })?;
                validate_symlink_target(&entry.path, target)?;
                if wants(&entry.path) && !options.limits.allow_symlinks {
                    return Err(KratError::UnsafePath(format!(
                        "archive contains symbolic link '{}'; symlinks are rejected by default",
                        entry.path
                    )));
                }
            }
        }
        if let Some(names) = &options.selection {
            let known: HashSet<&str> = entries.iter().map(|e| e.path.as_str()).collect();
            for name in names {
                if !known.contains(name.as_str()) {
                    warnings.push(format!("requested entry '{name}' was not found"));
                }
            }
        }

        fs::create_dir_all(&options.dest)?;
        let selected_files = entries
            .iter()
            .filter(|e| e.kind == KgbEntryKind::File && wants(&e.path))
            .count() as u32;
        let last_wanted = entries
            .iter()
            .rposition(|e| e.kind == KgbEntryKind::File && wants(&e.path));
        let bytes_total: u64 = last_wanted
            .map(|idx| {
                entries[..=idx]
                    .iter()
                    .filter(|e| e.kind == KgbEntryKind::File)
                    .map(|e| e.size)
                    .sum()
            })
            .unwrap_or(0);

        let reporter =
            ProgressReporter::new("extract", bytes_total, selected_files, progress.clone());
        reporter.set_stage("Extracting (KGB v3 blocks)");

        let mut files_extracted = 0u32;
        let mut dirs_created = 0u32;
        let mut bytes_written = 0u64;
        let mut entries_skipped = 0u32;
        let mut solid_offset = 0u64;
        let policy = options.effective_conflict();

        for (index, entry) in entries.iter().enumerate() {
            cancel.check()?;
            match entry.kind {
                KgbEntryKind::Dir => {
                    if wants(&entry.path) {
                        let target = prepare_output_path(&options.dest, &entry.path)?;
                        match fs::symlink_metadata(&target) {
                            Ok(meta) if meta.file_type().is_symlink() => {
                                return Err(KratError::UnsafePath(format!(
                                    "refusing to use existing symlink as directory: {}",
                                    target.display()
                                )));
                            }
                            Ok(meta) if meta.is_dir() => {}
                            Ok(_) => {
                                return Err(KratError::Io(io::Error::new(
                                    io::ErrorKind::AlreadyExists,
                                    format!("{} exists and is not a directory", target.display()),
                                )));
                            }
                            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                                fs::create_dir_all(&target)?;
                                dirs_created += 1;
                            }
                            Err(e) => return Err(e.into()),
                        }
                    }
                }
                KgbEntryKind::Symlink => {
                    if wants(&entry.path) {
                        if !options.limits.allow_symlinks {
                            return Err(KratError::UnsafePath(format!(
                                "archive contains symbolic link '{}'; symlinks are rejected by default",
                                entry.path
                            )));
                        }
                        let link_target = entry.target.as_deref().ok_or_else(|| {
                            KratError::InvalidArchive(format!(
                                "symlink '{}' has no target",
                                entry.path
                            ))
                        })?;
                        let Some(target_path) =
                            resolve_conflict_target(&options.dest, &entry.path, policy)?
                        else {
                            entries_skipped += 1;
                            continue;
                        };
                        if let Ok(meta) = fs::symlink_metadata(&target_path) {
                            if meta.is_dir() {
                                return Err(KratError::Io(io::Error::new(
                                    io::ErrorKind::AlreadyExists,
                                    format!("{} is a directory", target_path.display()),
                                )));
                            }
                            let _ = fs::remove_file(&target_path);
                        }
                        create_symlink(link_target, &target_path)?;
                        files_extracted += 1;
                        reporter.add_file();
                    }
                }
                KgbEntryKind::File => {
                    let Some(last_idx) = last_wanted else {
                        break;
                    };
                    if index > last_idx {
                        break;
                    }
                    let wanted = wants(&entry.path);
                    let resolved = if wanted {
                        resolve_conflict_target(&options.dest, &entry.path, policy)?
                    } else {
                        None
                    };
                    if let Some(target_path) = resolved {
                        cancel.check()?;
                        let data = self.read_solid_range(solid_offset, entry.size, cancel)?;
                        let mut staged = StagedFile::create(&target_path, true)?;
                        staged.write_all(&data)?;
                        let crc = crc32fast::hash(&data);
                        if crc != entry.crc32 {
                            return Err(KratError::InvalidArchive(format!(
                                "CRC-32 mismatch for '{}' (expected {:08x}, got {crc:08x}); archive is corrupted",
                                entry.path, entry.crc32
                            )));
                        }
                        staged.commit()?;
                        files_extracted += 1;
                        bytes_written += entry.size;
                        reporter.add_bytes(entry.size, Some(&entry.path));
                        reporter.add_file();
                    } else {
                        reporter.add_bytes(entry.size, Some(&entry.path));
                        entries_skipped += 1;
                    }
                }
            }
            if entry.kind == KgbEntryKind::File {
                solid_offset += entry.size;
            }
        }

        reporter.finish("Extraction complete");
        Ok(ExtractReport {
            format: Format::Kgb,
            dest: options.dest.display().to_string(),
            files_extracted,
            dirs_created,
            bytes_written,
            entries_skipped,
            elapsed_ms: started.elapsed().as_millis() as u64,
            warnings,
        })
    }

    pub fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        let started = Instant::now();
        cancel.check()?;
        let entries = self.header.entries.clone();
        let total_uncompressed = self.header.total_uncompressed;
        let mem_level = self.header.mem_level;
        let limits = SecurityLimits::default();
        let mut guard = BombGuard::new(limits);
        for entry in &entries {
            guard.check_entry(&entry.to_meta(mem_level))?;
        }
        let file_count = entries
            .iter()
            .filter(|e| e.kind == KgbEntryKind::File)
            .count() as u32;
        let reporter =
            ProgressReporter::new("test", total_uncompressed, file_count, progress.clone());
        reporter.set_stage("Verifying KGB v3 archive");

        let block_count = self.header.block_count as usize;
        let mut bad: Vec<usize> = Vec::new();
        let mut bytes_verified = 0u64;
        let mut saw_wrong_password = false;
        for i in 0..block_count {
            cancel.check()?;
            match self.verify_block(i) {
                Ok(data) => bytes_verified += data.len() as u64,
                Err(KratError::PasswordRequired) => return Err(KratError::PasswordRequired),
                Err(KratError::WrongPassword) => {
                    saw_wrong_password = true;
                    bad.push(i);
                }
                Err(_) => bad.push(i),
            }
        }
        let mut failures: Vec<String> = Vec::new();
        if !bad.is_empty() {
            match self.recover_blocks(&bad) {
                Ok(recovered) => {
                    for (gi, data) in recovered {
                        bytes_verified += data.len() as u64;
                        reporter.add_bytes(data.len() as u64, Some(&format!("<block {gi}>")));
                    }
                }
                Err(e) => {
                    if saw_wrong_password {
                        return Err(KratError::WrongPassword);
                    }
                    failures.push(format!(
                        "blocks {bad:?} could not be recovered from parity: {e}"
                    ));
                }
            }
        }
        for entry in &entries {
            if entry.kind == KgbEntryKind::File {
                reporter.add_file();
            }
        }
        reporter.finish("Verification complete");
        Ok(TestReport {
            format: Format::Kgb,
            ok: failures.is_empty(),
            files_checked: file_count,
            bytes_verified,
            failures,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

pub fn create_kgb_v3(
    options: &CreateOptions,
    v3: &KgbV3Options,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    let started = Instant::now();
    cancel.check()?;
    let level = v3.level.min(9);
    let profile = v3.profile;
    if profile > 1 {
        return Err(KratError::UnsupportedFeature(format!(
            "unsupported KGB v3 codec profile {profile}"
        )));
    }
    if !(BLOCK_SIZE_LOG_MIN..=BLOCK_SIZE_LOG_MAX).contains(&v3.block_size_log) {
        return Err(KratError::InvalidArchive(format!(
            "invalid KGB v3 block size log {}",
            v3.block_size_log
        )));
    }
    if v3.recovery_blocks > MAX_RECOVERY_BLOCKS {
        return Err(KratError::InvalidArchive(format!(
            "invalid KGB v3 recovery block count {}",
            v3.recovery_blocks
        )));
    }
    let collection = collect_sources(&options.sources, &options.destination)?;

    if let Some(parent) = options.destination.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent)?;
        }
    }
    if let Ok(meta) = fs::symlink_metadata(&options.destination) {
        if meta.file_type().is_symlink() {
            return Err(KratError::UnsafePath(format!(
                "refusing to write an archive through symlink {}",
                options.destination.display()
            )));
        }
        if meta.is_dir() {
            return Err(KratError::Other(format!(
                "destination {} is a directory",
                options.destination.display()
            )));
        }
    }

    let crc_reporter = ProgressReporter::new(
        "create",
        collection.total_bytes,
        collection.file_count,
        progress.clone(),
    );
    crc_reporter.set_stage("Checksumming inputs");
    let mut buf = vec![0u8; 256 * 1024];
    let mut entries: Vec<KgbEntry> = Vec::with_capacity(collection.entries.len());
    let mut files_done = 0u32;

    for source in &collection.entries {
        cancel.check()?;
        let mtime = fs::metadata(&source.source_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .map(system_time_to_unix)
            .unwrap_or(0);
        let archive_path = normalize_archive_name(&source.archive_path)?;
        if source.is_dir {
            entries.push(KgbEntry {
                path: archive_path,
                kind: KgbEntryKind::Dir,
                size: 0,
                crc32: 0,
                mtime,
                target: None,
            });
            continue;
        }
        let mut file = File::open(&source.source_path)?;
        let mut hasher = crc32fast::Hasher::new();
        let mut size = 0u64;
        loop {
            cancel.check()?;
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            size += n as u64;
            crc_reporter.add_bytes(n as u64, Some(&archive_path));
        }
        files_done += 1;
        crc_reporter.set_files(files_done);
        entries.push(KgbEntry {
            path: archive_path,
            kind: KgbEntryKind::File,
            size,
            crc32: hasher.finalize(),
            mtime,
            target: None,
        });
    }
    crc_reporter.finish("Inputs checksummed");

    let total_uncompressed: u64 = entries
        .iter()
        .filter(|e| e.kind == KgbEntryKind::File)
        .map(|e| e.size)
        .sum();
    let block_size = 1u64 << v3.block_size_log;
    let block_count = if total_uncompressed == 0 {
        0
    } else {
        total_uncompressed.div_ceil(block_size)
    } as u32;

    // Split the solid stream into independent raw blocks.
    let mut raw_blocks: Vec<Vec<u8>> = Vec::with_capacity(block_count as usize);
    if block_count > 0 {
        let mut cur: Vec<u8> = Vec::with_capacity(block_size as usize);
        for source in &collection.entries {
            if source.is_dir {
                continue;
            }
            cancel.check()?;
            let mut file = File::open(&source.source_path)?;
            loop {
                cancel.check()?;
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                cur.extend_from_slice(&buf[..n]);
                while cur.len() >= block_size as usize {
                    raw_blocks.push(cur.drain(..block_size as usize).collect());
                }
            }
        }
        if !cur.is_empty() {
            raw_blocks.push(cur);
        }
    }
    debug_assert_eq!(raw_blocks.len(), block_count as usize);

    // Compress each block independently and in parallel.
    crc_reporter.set_stage("Compressing blocks in parallel (PAQ6 lineage)");
    let payloads: Vec<BlockPayload> = raw_blocks
        .into_par_iter()
        .map(|raw| -> Result<BlockPayload> {
            cancel.check()?;
            let mut encoder = CmEncoder::new_profile(Vec::new(), level, profile)?;
            encoder.compress(&raw)?;
            let compressed = encoder.finish()?;
            let crc32 = crc32fast::hash(&raw);
            let raw_len = raw.len();
            let (stored, flags) = if compressed.len() < raw.len() {
                (compressed, 0)
            } else {
                (raw, FLAG_RAW)
            };
            Ok(BlockPayload {
                stored,
                flags,
                crc32,
                raw_len,
            })
        })
        .collect::<Result<Vec<BlockPayload>>>()?;

    let encrypted = options.effective_password().is_some();
    let (salt, nonce_base, key) = if encrypted {
        let salt = random_16()?;
        let nonce = random_16()?;
        let key = derive_key(options.effective_password().unwrap_or_default(), &salt)?;
        (Some(salt), Some(nonce), Some(key))
    } else {
        (None, None, None)
    };

    let header_bytes = encode_header_v3(
        level,
        encrypted,
        salt,
        nonce_base,
        v3.block_size_log,
        v3.recovery_blocks,
        &entries,
        block_count,
        total_uncompressed,
    )?;
    let header_hash = sha256_16(&header_bytes[..header_bytes.len() - 16]);
    let header_len = header_bytes.len() as u64;

    let result = (|| -> Result<Vec<u8>> {
        let mut out = Vec::new();
        out.extend_from_slice(&header_bytes);

        let index_len = block_count as usize * INDEX_ENTRY_LEN;
        let mut offset = header_len + index_len as u64;
        let mut index_bytes = Vec::with_capacity(index_len);
        let mut data_blocks = Vec::new();
        for (i, payload) in payloads.iter().enumerate() {
            let ct = match &key {
                Some(key) => encrypt_block(
                    key,
                    nonce_base.as_ref().expect("nonce present when encrypted"),
                    &header_hash,
                    i as u64,
                    payload.raw_len as u64,
                    &payload.stored,
                )?,
                None => payload.stored.clone(),
            };
            let flags = payload.flags | if encrypted { FLAG_ENCRYPTED } else { 0 };
            index_bytes.extend_from_slice(&offset.to_le_bytes());
            index_bytes.extend_from_slice(&(ct.len() as u32).to_le_bytes());
            index_bytes.extend_from_slice(&(payload.raw_len as u32).to_le_bytes());
            index_bytes.extend_from_slice(&payload.crc32.to_le_bytes());
            index_bytes.extend_from_slice(&flags.to_le_bytes());
            offset += ct.len() as u64;
            data_blocks.push(ct);
        }
        out.extend_from_slice(&index_bytes);
        for ct in data_blocks {
            out.extend_from_slice(&ct);
        }

        // Parity: one RS stripe per 255 data blocks, `recovery_blocks` parity blocks per stripe.
        let p_len = payloads.iter().map(|p| p.stored.len()).max().unwrap_or(0);
        let stripes = block_count.div_ceil(STRIPE_BLOCKS as u32) as usize;
        let ondisk = p_len + if encrypted { AEAD_TAG_LEN } else { 0 };
        let mut parity_blocks = Vec::new();
        if p_len > 0 {
            let gf = recovery::Gf256::new();
            for stripe in 0..stripes {
                let s0 = stripe * STRIPE_BLOCKS;
                let n = (block_count as usize - s0).min(STRIPE_BLOCKS);
                let blocks: Vec<&[u8]> = payloads[s0..s0 + n]
                    .iter()
                    .map(|p| p.stored.as_slice())
                    .collect();
                let parities =
                    recovery::encode_parity(&gf, &blocks, v3.recovery_blocks as usize, p_len);
                for (j, parity) in parities.into_iter().enumerate() {
                    let gi = block_count as usize + stripe * v3.recovery_blocks as usize + j;
                    let ct = match &key {
                        Some(key) => encrypt_block(
                            key,
                            nonce_base.as_ref().expect("nonce present when encrypted"),
                            &header_hash,
                            gi as u64,
                            p_len as u64,
                            &parity,
                        )?,
                        None => parity,
                    };
                    parity_blocks.push(ct);
                }
            }
        }
        for ct in &parity_blocks {
            debug_assert_eq!(ct.len(), ondisk);
            out.extend_from_slice(ct);
        }
        Ok(out)
    })();
    let image = match result {
        Ok(image) => image,
        Err(err) => {
            let _ = fs::remove_file(&options.destination);
            return Err(err);
        }
    };

    let mut file = File::create(&options.destination)?;
    file.write_all(&image)?;
    file.sync_all()?;

    let bytes_out = fs::metadata(&options.destination)?.len();
    let ratio = if collection.total_bytes > 0 {
        bytes_out as f64 / collection.total_bytes as f64
    } else {
        0.0
    };
    Ok(CreateReport {
        format: Format::Kgb,
        destination: options.destination.display().to_string(),
        files: collection.file_count,
        dirs: collection.dir_count,
        bytes_in: collection.total_bytes,
        bytes_out,
        ratio,
        elapsed_ms: started.elapsed().as_millis() as u64,
        warnings: collection.skipped,
    })
}

fn read_u8(cursor: &mut Cursor<&[u8]>) -> Result<u8> {
    let mut buf = [0u8; 1];
    cursor.read_exact(&mut buf).map_err(|_| eof())?;
    Ok(buf[0])
}

fn read_u16(cursor: &mut Cursor<&[u8]>) -> Result<u16> {
    let mut buf = [0u8; 2];
    cursor.read_exact(&mut buf).map_err(|_| eof())?;
    Ok(u16::from_le_bytes(buf))
}

fn read_u32(cursor: &mut Cursor<&[u8]>) -> Result<u32> {
    let mut buf = [0u8; 4];
    cursor.read_exact(&mut buf).map_err(|_| eof())?;
    Ok(u32::from_le_bytes(buf))
}

fn read_u64(cursor: &mut Cursor<&[u8]>) -> Result<u64> {
    let mut buf = [0u8; 8];
    cursor.read_exact(&mut buf).map_err(|_| eof())?;
    Ok(u64::from_le_bytes(buf))
}

fn read_u64_at(bytes: &[u8], base: usize) -> Result<u64> {
    bytes.get(base..base + 8).map_or(Err(eof()), |b| {
        Ok(u64::from_le_bytes(b.try_into().unwrap()))
    })
}

fn read_u32_at(bytes: &[u8], base: usize) -> Result<u32> {
    bytes.get(base..base + 4).map_or(Err(eof()), |b| {
        Ok(u32::from_le_bytes(b.try_into().unwrap()))
    })
}

fn eof() -> KratError {
    KratError::InvalidArchive("unexpected end of KGB v3 archive".into())
}

mod recovery {
    use krat_core::{KratError, Result};

    const POLY: u32 = 0x11d;

    pub(super) struct Gf256 {
        exp: [u8; 512],
        log: [u8; 256],
    }

    impl Gf256 {
        pub(super) fn new() -> Self {
            let mut exp = [0u8; 512];
            let mut log = [0u8; 256];
            let mut x: u32 = 1;
            for i in 0..255 {
                exp[i as usize] = x as u8;
                log[x as usize] = i as u8;
                x = gf_mul_raw(x, 2);
            }
            for i in 255..512 {
                exp[i as usize] = exp[(i - 255) as usize];
            }
            Self { exp, log }
        }

        #[inline(always)]
        pub(super) fn mul(&self, a: u8, b: u8) -> u8 {
            if a == 0 || b == 0 {
                return 0;
            }
            self.exp[self.log[a as usize] as usize + self.log[b as usize] as usize]
        }

        pub(super) fn pow(&self, a: u8, mut e: u32) -> u8 {
            if a == 0 {
                return if e == 0 { 1 } else { 0 };
            }
            if e == 0 {
                return 1;
            }
            let mut result = 1u8;
            let mut base = a;
            while e > 0 {
                if e & 1 == 1 {
                    result = self.mul(result, base);
                }
                base = self.mul(base, base);
                e >>= 1;
            }
            result
        }

        pub(super) fn inv(&self, a: u8) -> u8 {
            debug_assert!(a != 0);
            self.exp[255 - self.log[a as usize] as usize]
        }
    }

    fn gf_mul_raw(mut a: u32, mut b: u32) -> u32 {
        let mut p = 0u32;
        while b > 0 {
            if b & 1 == 1 {
                p ^= a;
            }
            b >>= 1;
            a <<= 1;
            if a & 0x100 != 0 {
                a ^= POLY;
            }
        }
        p
    }

    /// XOR/Reed-Solomon parity over a stripe of `n` data blocks.
    /// Parity block `j` is `XOR_k gf_mul((k+1)^j, block_k)`, i.e. a Vandermonde RS code
    /// over GF(256) (polynomial 0x11d, generator 2). With `recovery_blocks = 1` this is a
    /// plain XOR parity block; with up to 4 parity blocks any same number of erased blocks
    /// within the stripe can be reconstructed by inverting the Vandermonde system.
    pub(super) fn encode_parity(
        gf: &Gf256,
        blocks: &[&[u8]],
        parity_count: usize,
        pad_len: usize,
    ) -> Vec<Vec<u8>> {
        let mut parities = vec![vec![0u8; pad_len]; parity_count];
        for (j, p) in parities.iter_mut().enumerate() {
            for (k, block) in blocks.iter().enumerate() {
                let coeff = gf.pow((k + 1) as u8, j as u32);
                if coeff == 0 {
                    continue;
                }
                for i in 0..pad_len {
                    let x = if i < block.len() { block[i] } else { 0 };
                    p[i] ^= gf.mul(coeff, x);
                }
            }
        }
        parities
    }

    /// Reconstruct `erased` blocks within one stripe from surviving blocks and parity.
    /// Returns the padded stored bytes (length `pad_len`) for each erased block, in the
    /// same order as `erased`.
    pub(super) fn recover_stripe(
        gf: &Gf256,
        surviving: &[(usize, &[u8])],
        parities: &[&[u8]],
        erased: &[usize],
        pad_len: usize,
    ) -> Result<Vec<Vec<u8>>> {
        let m = erased.len();
        if m == 0 {
            return Ok(Vec::new());
        }
        let r = parities.len();
        if m > r {
            return Err(KratError::InvalidArchive(
                "more erased blocks than parity blocks".into(),
            ));
        }
        // RHS[j] = parity[j] XOR sum over surviving blocks of coeff(p, j) * block[p]
        let mut rhs: Vec<Vec<u8>> = vec![vec![0u8; pad_len]; r];
        for (j, p) in rhs.iter_mut().enumerate() {
            for i in 0..pad_len {
                let mut acc = if i < parities[j].len() {
                    parities[j][i]
                } else {
                    0
                };
                for (p, block) in surviving {
                    let coeff = gf.pow((p + 1) as u8, j as u32);
                    if coeff == 0 {
                        continue;
                    }
                    let x = if i < block.len() { block[i] } else { 0 };
                    acc ^= gf.mul(coeff, x);
                }
                p[i] = acc;
            }
        }
        // M[j][e] = (erased[e]+1)^j ; solve M * X = RHS per byte position.
        let m_mat: Vec<Vec<u8>> = (0..m)
            .map(|j| {
                (0..m)
                    .map(|e| gf.pow((erased[e] + 1) as u8, j as u32))
                    .collect()
            })
            .collect();
        let inv = invert_matrix(gf, &m_mat)
            .ok_or_else(|| KratError::InvalidArchive("singular Reed-Solomon system".into()))?;
        let mut recovered = vec![vec![0u8; pad_len]; m];
        for i in 0..pad_len {
            for e in 0..m {
                let mut acc = 0u8;
                for j in 0..m {
                    acc ^= gf.mul(inv[e][j], rhs[j][i]);
                }
                recovered[e][i] = acc;
            }
        }
        Ok(recovered)
    }

    /// Invert an m x m matrix over GF(256) by Gaussian elimination; returns None if singular.
    fn invert_matrix(gf: &Gf256, a: &[Vec<u8>]) -> Option<Vec<Vec<u8>>> {
        let n = a.len();
        let mut mtx: Vec<Vec<u8>> = (0..n)
            .map(|i| {
                let mut row = a[i].clone();
                row.resize(2 * n, 0);
                row[n + i] = 1;
                row
            })
            .collect();
        for col in 0..n {
            let pivot = (col..n).find(|&row| mtx[row][col] != 0)?;
            if pivot != col {
                mtx.swap(col, pivot);
            }
            let inv = gf.inv(mtx[col][col]);
            for value in mtx[col].iter_mut() {
                *value = gf.mul(*value, inv);
            }
            for row in 0..n {
                if row != col && mtx[row][col] != 0 {
                    let factor = mtx[row][col];
                    for c in 0..(2 * n) {
                        mtx[row][c] ^= gf.mul(factor, mtx[col][c]);
                    }
                }
            }
        }
        Some(mtx.iter().map(|row| row[n..].to_vec()).collect())
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_header_v3(
    mem_level: u8,
    encrypted: bool,
    salt: Option<[u8; 16]>,
    nonce_base: Option<[u8; 16]>,
    block_size_log: u8,
    recovery_blocks: u8,
    entries: &[KgbEntry],
    block_count: u32,
    total_uncompressed: u64,
) -> Result<Vec<u8>> {
    if mem_level > 9 {
        return Err(KratError::InvalidArchive(format!(
            "invalid KGB v3 memory level -m{mem_level}"
        )));
    }
    if !(BLOCK_SIZE_LOG_MIN..=BLOCK_SIZE_LOG_MAX).contains(&block_size_log) {
        return Err(KratError::InvalidArchive(format!(
            "invalid KGB v3 block size log {block_size_log}"
        )));
    }
    if recovery_blocks > MAX_RECOVERY_BLOCKS {
        return Err(KratError::InvalidArchive(format!(
            "invalid KGB v3 recovery block count {recovery_blocks}"
        )));
    }
    if entries.len() > u32::MAX as usize {
        return Err(KratError::InvalidArchive("too many entries".into()));
    }
    let mut out = Vec::new();
    out.extend_from_slice(KGB_MAGIC_V3);
    out.push(u8::from(encrypted));
    out.push(mem_level);
    out.push(crate::container::KGB_CODEC_PROFILE_V2);
    out.push(block_size_log);
    out.push(recovery_blocks);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    out.extend_from_slice(&block_count.to_le_bytes());
    out.extend_from_slice(&total_uncompressed.to_le_bytes());
    if encrypted {
        out.extend_from_slice(
            &salt.ok_or_else(|| KratError::Other("missing encryption salt".into()))?,
        );
        out.extend_from_slice(
            &nonce_base.ok_or_else(|| KratError::Other("missing encryption nonce".into()))?,
        );
    }
    for entry in entries {
        let kind = match entry.kind {
            KgbEntryKind::File => 0u8,
            KgbEntryKind::Dir => 1u8,
            KgbEntryKind::Symlink => 2u8,
        };
        out.push(kind);
        write_string(&mut out, &entry.path)?;
        if entry.kind == KgbEntryKind::Symlink {
            let target = entry.target.as_deref().ok_or_else(|| {
                KratError::InvalidArchive(format!("symlink '{}' has no target", entry.path))
            })?;
            write_string(&mut out, target)?;
        }
        out.extend_from_slice(&entry.mtime.to_le_bytes());
        if entry.kind == KgbEntryKind::File {
            out.extend_from_slice(&entry.size.to_le_bytes());
            out.extend_from_slice(&entry.crc32.to_le_bytes());
        }
    }
    let hash = sha256_16(&out);
    out.extend_from_slice(&hash);
    Ok(out)
}

fn normalize_archive_name(name: &str) -> Result<String> {
    let trimmed = name.trim_end_matches('/');
    let path = sanitize_entry_path(trimmed)?;
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    Ok(parts.join("/"))
}
