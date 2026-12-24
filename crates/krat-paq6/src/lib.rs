#![forbid(unsafe_code)]

pub mod codec;
pub mod container;
pub mod crypto;

pub use codec::{memory_bytes, CmDecoder, CmEncoder};
pub use container::{
    create_kgb, encode_header, parse_header, KgbEntry, KgbEntryKind, KgbHeader, KgbReader,
    KGB_MAGIC,
};
