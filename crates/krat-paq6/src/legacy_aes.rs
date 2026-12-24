const RCON: [u8; 7] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AesError {
    InvalidLength,
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0u8;
    for _ in 0..8 {
        if b & 1 != 0 {
            product ^= a;
        }
        let high = a & 0x80;
        a <<= 1;
        if high != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
    }
    product
}

fn gf_pow(mut base: u8, mut exponent: u32) -> u8 {
    let mut result = 1u8;
    while exponent > 0 {
        if exponent & 1 == 1 {
            result = gf_mul(result, base);
        }
        base = gf_mul(base, base);
        exponent >>= 1;
    }
    result
}

fn gf_inverse(value: u8) -> u8 {
    if value == 0 {
        0
    } else {
        gf_pow(value, 254)
    }
}

fn build_sbox() -> [u8; 256] {
    let mut sbox = [0u8; 256];
    for value in 0u8..=255 {
        let inverted = gf_inverse(value);
        let mut transformed = inverted;
        transformed ^= inverted.rotate_left(1);
        transformed ^= inverted.rotate_left(2);
        transformed ^= inverted.rotate_left(3);
        transformed ^= inverted.rotate_left(4);
        sbox[value as usize] = transformed ^ 0x63;
    }
    sbox
}

fn rot_word(word: [u8; 4]) -> [u8; 4] {
    [word[1], word[2], word[3], word[0]]
}

fn add_round_key(state: &mut [u8; 16], round_key: &[u8; 16]) {
    for i in 0..16 {
        state[i] ^= round_key[i];
    }
}

fn inv_shift_rows(state: &mut [u8; 16]) {
    let shifted = *state;
    for row in 0..4 {
        for column in 0..4 {
            let source = row + 4 * ((column + 4 - row) % 4);
            state[row + 4 * column] = shifted[source];
        }
    }
}

fn inv_sub_bytes(state: &mut [u8; 16], sbox: &[u8; 256]) {
    for byte in state.iter_mut() {
        *byte = sbox[*byte as usize];
    }
}

fn inv_mix_columns(state: &mut [u8; 16], multiply: &dyn Fn(u8, u8) -> u8) {
    for column in 0..4 {
        let offset = 4 * column;
        let a0 = state[offset];
        let a1 = state[offset + 1];
        let a2 = state[offset + 2];
        let a3 = state[offset + 3];
        state[offset] = multiply(14, a0) ^ multiply(11, a1) ^ multiply(13, a2) ^ multiply(9, a3);
        state[offset + 1] =
            multiply(9, a0) ^ multiply(14, a1) ^ multiply(11, a2) ^ multiply(13, a3);
        state[offset + 2] =
            multiply(13, a0) ^ multiply(9, a1) ^ multiply(14, a2) ^ multiply(11, a3);
        state[offset + 3] =
            multiply(11, a0) ^ multiply(13, a1) ^ multiply(9, a2) ^ multiply(14, a3);
    }
}

pub struct Aes256 {
    round_keys: [[u8; 16]; 15],
    inv_sbox: [u8; 256],
    exp: [u8; 256],
    log: [u8; 256],
}

impl Aes256 {
    pub fn new(key: &[u8; 32]) -> Self {
        let sbox = build_sbox();
        let mut inv_sbox = [0u8; 256];
        for (index, &value) in sbox.iter().enumerate() {
            inv_sbox[value as usize] = index as u8;
        }

        let mut words = [[0u8; 4]; 60];
        for index in 0..8 {
            words[index].copy_from_slice(&key[4 * index..4 * index + 4]);
        }
        for index in 8..60 {
            let mut temp = words[index - 1];
            if index % 8 == 0 {
                temp = rot_word(temp);
                for byte in temp.iter_mut() {
                    *byte = sbox[*byte as usize];
                }
                temp[0] ^= RCON[index / 8 - 1];
            } else if index % 8 == 4 {
                for byte in temp.iter_mut() {
                    *byte = sbox[*byte as usize];
                }
            }
            for byte in 0..4 {
                words[index][byte] = words[index - 8][byte] ^ temp[byte];
            }
        }

        let mut round_keys = [[0u8; 16]; 15];
        for (round, key) in round_keys.iter_mut().enumerate() {
            for word in 0..4 {
                let source = 4 * round + word;
                key[4 * word..4 * word + 4].copy_from_slice(&words[source]);
            }
        }

        let mut exp = [0u8; 256];
        let mut log = [0u8; 256];
        let mut value = 1u8;
        for (index, slot) in exp.iter_mut().take(255).enumerate() {
            *slot = value;
            log[value as usize] = index as u8;
            value = gf_mul(value, 3);
        }

        Self {
            round_keys,
            inv_sbox,
            exp,
            log,
        }
    }

    fn multiply(&self, a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            0
        } else {
            let sum = self.log[a as usize] as usize + self.log[b as usize] as usize;
            self.exp[sum % 255]
        }
    }

    fn decrypt_state(&self, state: &mut [u8; 16]) {
        add_round_key(state, &self.round_keys[14]);
        for round in (1..14).rev() {
            inv_shift_rows(state);
            inv_sub_bytes(state, &self.inv_sbox);
            add_round_key(state, &self.round_keys[round]);
            let multiply = |a: u8, b: u8| self.multiply(a, b);
            inv_mix_columns(state, &multiply);
        }
        inv_shift_rows(state);
        inv_sub_bytes(state, &self.inv_sbox);
        add_round_key(state, &self.round_keys[0]);
    }

    pub fn decrypt_block(&self, block: &mut [u8; 16]) {
        self.decrypt_state(block);
    }

    pub fn decrypt_ecb_in_place(&self, buffer: &mut [u8]) -> Result<(), AesError> {
        if !buffer.len().is_multiple_of(16) {
            return Err(AesError::InvalidLength);
        }
        for block in buffer.as_chunks_mut::<16>().0 {
            let mut state = [0u8; 16];
            state.copy_from_slice(block);
            self.decrypt_state(&mut state);
            block.copy_from_slice(&state);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_hex(text: &str) -> Vec<u8> {
        assert!(text.len().is_multiple_of(2));
        text.as_bytes()
            .chunks(2)
            .map(|pair| {
                let high = (pair[0] as char).to_digit(16).expect("hex digit") as u8;
                let low = (pair[1] as char).to_digit(16).expect("hex digit") as u8;
                (high << 4) | low
            })
            .collect()
    }

    fn hex_array(text: &str) -> [u8; 32] {
        let bytes = decode_hex(text);
        let mut array = [0u8; 32];
        array.copy_from_slice(&bytes);
        array
    }

    #[test]
    fn aes256_ecb_fips197_decrypt_vector() {
        let key = hex_array("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
        let ciphertext = decode_hex("8ea2b7ca516745bfeafc49904b496089");
        let plaintext = decode_hex("00112233445566778899aabbccddeeff");
        let cipher = Aes256::new(&key);
        let mut block = [0u8; 16];
        block.copy_from_slice(&ciphertext);
        cipher.decrypt_block(&mut block);
        assert_eq!(&block, &plaintext[..]);
    }

    #[test]
    fn aes256_ecb_in_place_handles_multiple_blocks() {
        let key = hex_array("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
        let ciphertext = decode_hex("8ea2b7ca516745bfeafc49904b496089");
        let plaintext = decode_hex("00112233445566778899aabbccddeeff");
        let cipher = Aes256::new(&key);
        let mut buffer = vec![0u8; 48];
        buffer[..16].copy_from_slice(&ciphertext);
        buffer[16..32].copy_from_slice(&ciphertext);
        buffer[32..].copy_from_slice(&ciphertext);
        cipher.decrypt_ecb_in_place(&mut buffer).unwrap();
        assert_eq!(&buffer[..16], &plaintext[..]);
        assert_eq!(&buffer[16..32], &plaintext[..]);
        assert_eq!(&buffer[32..], &plaintext[..]);
    }

    #[test]
    fn aes256_ecb_rejects_non_block_length() {
        let key = hex_array("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
        let cipher = Aes256::new(&key);
        let mut buffer = [0u8; 15];
        assert_eq!(
            cipher.decrypt_ecb_in_place(&mut buffer),
            Err(AesError::InvalidLength)
        );
    }

    #[test]
    fn aes256_ecb_wrong_key_does_not_produce_plaintext() {
        let wrong_key =
            hex_array("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1e");
        let ciphertext = decode_hex("8ea2b7ca516745bfeafc49904b496089");
        let plaintext = decode_hex("00112233445566778899aabbccddeeff");
        let mut block = [0u8; 16];
        block.copy_from_slice(&ciphertext);
        Aes256::new(&wrong_key).decrypt_block(&mut block);
        assert_ne!(&block, &plaintext[..]);
    }
}
