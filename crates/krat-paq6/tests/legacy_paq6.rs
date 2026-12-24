use krat_paq6::LegacyPaq6Decoder;

const SAMPLE: &[u8] = include_bytes!("fixtures/legacy/sample.txt");
const SAMPLE_BIN: &[u8] = include_bytes!("fixtures/legacy/sample.bin");
const PAQ0: &[u8] = include_bytes!("fixtures/legacy/sample0.paq");
const PAQ1: &[u8] = include_bytes!("fixtures/legacy/sample1.paq");
const PAQ3: &[u8] = include_bytes!("fixtures/legacy/sample3.paq");
const PAQ4: &[u8] = include_bytes!("fixtures/legacy/sample4.paq");
const PAQ5: &[u8] = include_bytes!("fixtures/legacy/sample5.paq");
const PAQ6: &[u8] = include_bytes!("fixtures/legacy/sample6.paq");
const PAQ_BIN0: &[u8] = include_bytes!("fixtures/legacy/sample_bin0.paq");

fn decode(payload: &[u8], mem: u8, len: usize) -> Vec<u8> {
    let mut decoder = LegacyPaq6Decoder::new(payload, mem).unwrap();
    let mut out = vec![0u8; len];
    decoder.decode_into(&mut out).unwrap();
    out
}

#[test]
fn legacy_paq6_decodes_mem0_text() {
    assert_eq!(decode(PAQ0, 0, SAMPLE.len()), SAMPLE);
}

#[test]
fn legacy_paq6_decodes_mem1_text() {
    assert_eq!(decode(PAQ1, 1, SAMPLE.len()), SAMPLE);
}

#[test]
fn legacy_paq6_decodes_mem3_text() {
    assert_eq!(decode(PAQ3, 3, SAMPLE.len()), SAMPLE);
}

#[test]
fn legacy_paq6_decodes_binary_mem0() {
    assert_eq!(decode(PAQ_BIN0, 0, SAMPLE_BIN.len()), SAMPLE_BIN);
}

#[test]
fn legacy_paq6_decodes_mem4_text() {
    assert_eq!(decode(PAQ4, 4, SAMPLE.len()), SAMPLE);
}

#[test]
fn legacy_paq6_decodes_mem5_text() {
    assert_eq!(decode(PAQ5, 5, SAMPLE.len()), SAMPLE);
}

#[test]
fn legacy_paq6_decodes_mem6_text() {
    assert_eq!(decode(PAQ6, 6, SAMPLE.len()), SAMPLE);
}
