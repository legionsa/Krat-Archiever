use std::io::{self, BufRead, BufReader, Read, Write};

use argon2::Argon2;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use krat_core::{KratError, Result};
use sha2::{Digest, Sha256};

pub const AEAD_CHUNK: usize = 1024 * 1024;
pub const AEAD_TAG: usize = 16;

/// Nonce length for XChaCha20-Poly1305 (192-bit nonce).
pub const NONCE_LEN: usize = 24;
/// Poly1305 tag length appended to every encrypted block.
pub const AEAD_TAG_LEN: usize = 16;

/// Encrypt a single v3 block. The nonce is `nonce_base || block_index (LE u64)`.
/// The AAD binds `header_hash || block_index (LE u64) || raw_len (LE u64)` so
/// ciphertext cannot be swapped between blocks or archives.
pub fn encrypt_block(
    key: &[u8; 32],
    nonce_base: &[u8; 16],
    header_hash: &[u8; 16],
    block_index: u64,
    raw_len: u64,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    let cipher = make_cipher(key)?;
    let nonce = XNonce::from(make_nonce(nonce_base, block_index));
    let mut aad = [0u8; 32];
    aad[..16].copy_from_slice(header_hash);
    aad[16..24].copy_from_slice(&block_index.to_le_bytes());
    aad[24..32].copy_from_slice(&raw_len.to_le_bytes());
    cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| KratError::Codec("AEAD encryption failed".into()))
}

/// Decrypt a single v3 block, authenticating nonce and AAD.
pub fn decrypt_block(
    key: &[u8; 32],
    nonce_base: &[u8; 16],
    header_hash: &[u8; 16],
    block_index: u64,
    raw_len: u64,
    ciphertext: &[u8],
) -> Result<Vec<u8>> {
    let cipher = make_cipher(key)?;
    let nonce = XNonce::from(make_nonce(nonce_base, block_index));
    let mut aad = [0u8; 32];
    aad[..16].copy_from_slice(header_hash);
    aad[16..24].copy_from_slice(&block_index.to_le_bytes());
    aad[24..32].copy_from_slice(&raw_len.to_le_bytes());
    cipher
        .decrypt(
            &nonce,
            Payload {
                msg: ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| {
            if block_index == 0 {
                KratError::WrongPassword
            } else {
                KratError::InvalidArchive(format!("block {block_index} failed authentication"))
            }
        })
}

pub fn sha256_16(data: &[u8]) -> [u8; 16] {
    let digest = Sha256::digest(data);
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

pub fn random_16() -> Result<[u8; 16]> {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf)
        .map_err(|e| KratError::Other(format!("OS randomness unavailable: {e}")))?;
    Ok(buf)
}

pub fn derive_key(password: &str, salt: &[u8; 16]) -> Result<[u8; 32]> {
    let mut key = [0u8; 32];
    let argon = Argon2::default();
    argon
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| KratError::Codec(format!("key derivation failed: {e}")))?;
    Ok(key)
}

fn make_nonce(base: &[u8; 16], counter: u64) -> [u8; 24] {
    let mut nonce = [0u8; 24];
    nonce[..16].copy_from_slice(base);
    nonce[16..24].copy_from_slice(&counter.to_le_bytes());
    nonce
}

fn make_aad(header_hash: &[u8; 16], last: bool) -> [u8; 17] {
    let mut aad = [0u8; 17];
    aad[..16].copy_from_slice(header_hash);
    aad[16] = u8::from(last);
    aad
}

fn make_cipher(key: &[u8; 32]) -> Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(key)
        .map_err(|e| KratError::Codec(format!("invalid encryption key: {e}")))
}

pub struct ChunkEncryptWriter<W: Write> {
    inner: W,
    cipher: XChaCha20Poly1305,
    nonce_base: [u8; 16],
    header_hash: [u8; 16],
    buf: Vec<u8>,
    counter: u64,
}

impl<W: Write> ChunkEncryptWriter<W> {
    pub fn new(
        inner: W,
        key: &[u8; 32],
        nonce_base: [u8; 16],
        header_hash: [u8; 16],
    ) -> Result<Self> {
        let mut buf = Vec::new();
        buf.try_reserve_exact(AEAD_CHUNK)
            .map_err(|_| KratError::Codec("not enough memory for the encryption buffer".into()))?;
        Ok(Self {
            inner,
            cipher: make_cipher(key)?,
            nonce_base,
            header_hash,
            buf,
            counter: 0,
        })
    }

    fn flush_chunk(&mut self, last: bool) -> io::Result<()> {
        let nonce = XNonce::from(make_nonce(&self.nonce_base, self.counter));
        let aad = make_aad(&self.header_hash, last);
        let ciphertext = self
            .cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: &self.buf,
                    aad: &aad,
                },
            )
            .map_err(|_| io::Error::other("AEAD encryption failed"))?;
        self.inner.write_all(&ciphertext)?;
        self.counter += 1;
        self.buf.clear();
        Ok(())
    }

    pub fn finish(mut self) -> Result<W> {
        self.flush_chunk(true)?;
        self.inner.flush()?;
        Ok(self.inner)
    }
}

impl<W: Write> Write for ChunkEncryptWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut written = 0usize;
        while written < data.len() {
            if self.buf.len() == AEAD_CHUNK {
                self.flush_chunk(false)?;
            }
            let take = (AEAD_CHUNK - self.buf.len()).min(data.len() - written);
            self.buf.extend_from_slice(&data[written..written + take]);
            written += take;
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct ChunkDecryptReader<R: Read> {
    inner: BufReader<R>,
    cipher: XChaCha20Poly1305,
    nonce_base: [u8; 16],
    header_hash: [u8; 16],
    counter: u64,
    plain: Vec<u8>,
    pos: usize,
    eof: bool,
    scratch: Vec<u8>,
}

impl<R: Read> ChunkDecryptReader<R> {
    pub fn new(
        inner: R,
        key: &[u8; 32],
        nonce_base: [u8; 16],
        header_hash: [u8; 16],
    ) -> Result<Self> {
        let mut scratch = Vec::new();
        scratch
            .try_reserve_exact(AEAD_CHUNK + AEAD_TAG)
            .map_err(|_| KratError::Codec("not enough memory for the decryption buffer".into()))?;
        scratch.resize(AEAD_CHUNK + AEAD_TAG, 0);
        Ok(Self {
            inner: BufReader::with_capacity(64 * 1024, inner),
            cipher: make_cipher(key)?,
            nonce_base,
            header_hash,
            counter: 0,
            plain: Vec::new(),
            pos: 0,
            eof: false,
            scratch,
        })
    }

    fn fill(&mut self) -> io::Result<bool> {
        if self.eof {
            return Ok(false);
        }
        let chunk_plus_tag = AEAD_CHUNK + AEAD_TAG;
        let mut filled = 0usize;
        while filled < chunk_plus_tag {
            let n = self.inner.read(&mut self.scratch[filled..chunk_plus_tag])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            self.eof = true;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "encrypted stream ended without a final authenticated chunk",
            ));
        }
        let last = if filled < chunk_plus_tag {
            true
        } else {
            self.inner.fill_buf()?.is_empty()
        };
        let nonce = XNonce::from(make_nonce(&self.nonce_base, self.counter));
        let aad = make_aad(&self.header_hash, last);
        let plain = self
            .cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: &self.scratch[..filled],
                    aad: &aad,
                },
            )
            .map_err(|_| {
                let kind = if self.counter == 0 {
                    io::ErrorKind::PermissionDenied
                } else {
                    io::ErrorKind::InvalidData
                };
                io::Error::new(
                    kind,
                    "AEAD authentication failed (wrong password, corrupted data, or tampering)",
                )
            })?;
        self.counter += 1;
        self.plain = plain;
        self.pos = 0;
        if last {
            self.eof = true;
        }
        Ok(true)
    }
}

impl<R: Read> Read for ChunkDecryptReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            if self.pos < self.plain.len() {
                let n = (self.plain.len() - self.pos).min(out.len());
                out[..n].copy_from_slice(&self.plain[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            if !self.fill()? {
                return Ok(0);
            }
        }
    }
}
