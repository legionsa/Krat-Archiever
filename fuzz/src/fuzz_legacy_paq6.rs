#![no_main]
use libfuzzer_sys::fuzz_target;
use std::io::Cursor;

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }
    let mem = (data[0] % 7) as u8; // 0..=6 memory preset
    let mut decoder = match krat_paq6::LegacyPaq6Decoder::new(Cursor::new(data), mem) {
        Ok(d) => d,
        Err(_) => return,
    };
    let mut out = vec![0u8; 64 * 1024];
    let _ = decoder.decode_into(&mut out);
});
