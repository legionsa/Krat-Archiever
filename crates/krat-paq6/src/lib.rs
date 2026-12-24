#![forbid(unsafe_code)]

pub mod codec;
pub mod container;
pub mod crypto;
pub mod legacy_aes;
pub mod legacy_kgb;
pub mod legacy_paq6;

pub use codec::{memory_bytes, CmDecoder, CmEncoder};
pub use container::{
    create_kgb, encode_header, parse_header, KgbEntry, KgbEntryKind, KgbHeader, KgbReader,
    KGB_MAGIC,
};
pub use legacy_aes::Aes256;
pub use legacy_kgb::{parse_legacy_header, LegacyFlavor, LegacyHeader, LegacyKgbReader};
pub use legacy_paq6::LegacyPaq6Decoder;
