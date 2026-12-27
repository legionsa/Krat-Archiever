#![forbid(unsafe_code)]

pub mod codec;
pub mod container;
pub mod crypto;
pub mod legacy_aes;
pub mod legacy_kgb;
pub mod legacy_paq6;
pub mod v3;

pub use codec::{memory_bytes, memory_bytes_for, CmDecoder, CmEncoder};
pub use container::{
    create_kgb, encode_header, encode_header_with_profile, parse_header, KgbEntry, KgbEntryKind,
    KgbHeader, KgbReader, KGB_CODEC_PROFILE_V2, KGB_MAGIC, KGB_MAGIC_V2,
};
pub use crypto::{decrypt_block, encrypt_block, NONCE_LEN};
pub use legacy_aes::Aes256;
pub use legacy_kgb::{parse_legacy_header, LegacyFlavor, LegacyHeader, LegacyKgbReader};
pub use legacy_paq6::LegacyPaq6Decoder;
pub use v3::{create_kgb_v3, KgbV3Options, KgbV3Reader, KGB_MAGIC_V3};
