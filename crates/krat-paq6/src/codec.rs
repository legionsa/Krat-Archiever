use std::io::{self, BufReader, BufWriter, Read, Write};
use std::sync::OnceLock;

use krat_core::{KratError, Result, PAQ6_MEMORY_MB};

const MB: usize = 1024 * 1024;
const STATE_INIT: u32 = 0x8000_0000;
const COUNT_CAP: usize = 160;
const WEIGHT_LIMIT: i32 = 1 << 20;
const MIX_SHIFT: i32 = 12;
const IO_BUF: usize = 256 * 1024;

struct Tables {
    stretch: [i16; 4096],
    squash: [i16; 4096],
    recip: [i32; COUNT_CAP + 1],
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut stretch = [0i16; 4096];
        stretch[0] = -2047;
        for (p, slot) in stretch.iter_mut().enumerate().skip(1) {
            if p == 4095 {
                *slot = 2047;
                continue;
            }
            let pf = p as f64;
            let value = (256.0 * (pf / (4096.0 - pf)).ln()).round() as i32;
            *slot = value.clamp(-2047, 2047) as i16;
        }
        let mut squash = [0i16; 4096];
        for (i, slot) in squash.iter_mut().enumerate() {
            let x = (i as f64 - 2048.0) / 256.0;
            let p = 4096.0 / (1.0 + (-x).exp());
            *slot = (p.round() as i32).clamp(1, 4095) as i16;
        }
        let mut recip = [0i32; COUNT_CAP + 1];
        for (n, slot) in recip.iter_mut().enumerate() {
            *slot = (65536.0 / (n as f64 + 1.5)).round() as i32;
        }
        Tables {
            stretch,
            squash,
            recip,
        }
    })
}

#[inline(always)]
fn update_state(state: &mut u32, bit: u8, recip: &[i32; COUNT_CAP + 1]) {
    let prob = (*state >> 16) as i32;
    let count = (*state & 0xffff) as usize;
    let target: i32 = if bit == 1 { 65535 } else { 0 };
    let r = recip[count.min(COUNT_CAP)];
    let delta = (((target - prob) as i64 * r as i64) >> 16) as i32;
    let new_prob = (prob + delta).clamp(1, 65535) as u32;
    let new_count = (count + 1).min(COUNT_CAP) as u32;
    *state = (new_prob << 16) | new_count;
}

#[inline(always)]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e3779b97f4a7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

#[inline(always)]
fn fast_range(key: u64, len: usize) -> usize {
    ((key as u128 * len as u128) >> 64) as usize
}

#[inline(always)]
fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

#[derive(Clone, Copy)]
enum ModelKind {
    Order(u8),
    Word,
    Sparse,
}

struct HashedModel {
    kind: ModelKind,
    table: Vec<u32>,
    seed: u64,
    index: usize,
}

struct MatchModel {
    buf: Vec<u8>,
    mask: usize,
    next_pos: usize,
    total: u64,
    table: Vec<u32>,
    ptr: usize,
    len: u32,
    predicted: u8,
}

impl MatchModel {
    fn new(buf_len: usize, table_len: usize) -> Result<Self> {
        let mut buf = Vec::new();
        buf.try_reserve_exact(buf_len).map_err(|_| {
            KratError::Codec(format!(
                "not enough memory for the {} MiB match buffer",
                buf_len / MB
            ))
        })?;
        buf.resize(buf_len, 0u8);
        let mut table = Vec::new();
        table.try_reserve_exact(table_len).map_err(|_| {
            KratError::Codec(format!(
                "not enough memory for the {} MiB match table",
                table_len * 4 / MB
            ))
        })?;
        table.resize(table_len, 0u32);
        Ok(Self {
            buf,
            mask: buf_len - 1,
            next_pos: 0,
            total: 0,
            table,
            ptr: 0,
            len: 0,
            predicted: 0,
        })
    }

    fn finish_byte(&mut self, byte: u8, history: u64) {
        let cur_pos = self.next_pos;
        self.buf[cur_pos] = byte;
        let next_pos = (cur_pos + 1) & self.mask;
        self.next_pos = next_pos;
        self.total += 1;

        if self.len > 0 {
            if byte == self.predicted {
                self.len = (self.len + 1).min(65535);
                self.ptr = (self.ptr + 1) & self.mask;
            } else {
                self.len = 0;
            }
        }

        if self.total >= 6 {
            let hash = splitmix64(history & 0xffff_ffff_ffff);
            let idx = fast_range(hash, self.table.len());
            if self.len == 0 {
                let stored = self.table[idx];
                if stored != 0 {
                    let q = (stored - 1) as usize;
                    let dist = (next_pos + self.buf.len() - q) & self.mask;
                    if dist > 6 {
                        let limit = (dist - 1).min(64).min(self.total as usize);
                        let mut matched = 0usize;
                        while matched < limit {
                            let i = matched + 1;
                            let a = self.buf[(next_pos + self.buf.len() - i) & self.mask];
                            let b = self.buf[(q + self.buf.len() - i) & self.mask];
                            if a != b {
                                break;
                            }
                            matched += 1;
                        }
                        if matched >= 6 {
                            self.ptr = q;
                            self.len = matched as u32;
                        }
                    }
                }
            }
            self.table[idx] = (next_pos + 1) as u32;
        }

        if self.len > 0 {
            self.predicted = self.buf[self.ptr];
        }
    }
}

struct LevelSpec {
    orders: &'static [u8],
    word: bool,
    sparse: bool,
    match_model: bool,
}

fn level_spec(level: u8, profile: u8) -> LevelSpec {
    let level = level.min(9);
    if profile >= 1 {
        return match level {
            0 => LevelSpec {
                orders: &[2, 3, 4],
                word: false,
                sparse: false,
                match_model: false,
            },
            1 => LevelSpec {
                orders: &[2, 3, 4, 5],
                word: false,
                sparse: false,
                match_model: false,
            },
            2 => LevelSpec {
                orders: &[2, 3, 4, 5, 6],
                word: true,
                sparse: false,
                match_model: false,
            },
            3 | 4 => LevelSpec {
                orders: &[2, 3, 4, 5, 6, 7],
                word: true,
                sparse: true,
                match_model: true,
            },
            _ => LevelSpec {
                orders: &[2, 3, 4, 5, 6, 7, 8],
                word: true,
                sparse: true,
                match_model: true,
            },
        };
    }
    match level {
        0 => LevelSpec {
            orders: &[2, 3],
            word: false,
            sparse: false,
            match_model: false,
        },
        1 => LevelSpec {
            orders: &[2, 3, 4],
            word: false,
            sparse: false,
            match_model: false,
        },
        2 => LevelSpec {
            orders: &[2, 3, 4],
            word: true,
            sparse: false,
            match_model: false,
        },
        3 | 4 => LevelSpec {
            orders: &[2, 3, 4, 6],
            word: true,
            sparse: true,
            match_model: true,
        },
        _ => LevelSpec {
            orders: &[2, 3, 4, 6, 8],
            word: true,
            sparse: true,
            match_model: true,
        },
    }
}

struct Layout {
    hashed_count: usize,
    slots_each: usize,
    match_buf: usize,
    match_table: usize,
    n_inputs: usize,
}

fn largest_power_of_two_le(value: usize) -> usize {
    if value == 0 {
        return 1;
    }
    if value.is_power_of_two() {
        value
    } else {
        value.next_power_of_two() / 2
    }
}

fn layout(level: u8, profile: u8) -> Layout {
    let level = level.min(9);
    let spec = level_spec(level, profile);
    let hashed_count = spec.orders.len() + usize::from(spec.word) + usize::from(spec.sparse);
    let n_model_inputs = 2 + hashed_count + usize::from(spec.match_model);
    let n_inputs = n_model_inputs + 1;
    let target_bytes = (PAQ6_MEMORY_MB[level as usize] * MB as f64) as usize;
    let fixed = 256 * 4 + 65536 * 4 + 2 * 256 * n_inputs * 4 + 1024 * 33 * 2;
    let match_buf = if spec.match_model {
        let cap = (target_bytes / 16).clamp(64 * 1024, 32 * MB);
        largest_power_of_two_le(cap)
    } else {
        0
    };
    let match_table = if spec.match_model {
        (match_buf / 4).max(1024)
    } else {
        0
    };
    let match_bytes = match_buf + match_table * 4;
    let budget = target_bytes.saturating_sub(fixed + match_bytes + 4096);
    let slots_each = (budget / 4 / hashed_count.max(1)).max(1024);
    Layout {
        hashed_count,
        slots_each,
        match_buf,
        match_table,
        n_inputs,
    }
}

pub fn memory_bytes(level: u8) -> u64 {
    memory_bytes_for(level, 0)
}

pub fn memory_bytes_for(level: u8, profile: u8) -> u64 {
    let layout = layout(level, profile);
    let spec = level_spec(level.min(9), profile);
    let hashed_count = spec.orders.len() + usize::from(spec.word) + usize::from(spec.sparse);
    let fixed = 256 * 4
        + 65536 * 4
        + 2 * 256 * layout.n_inputs * 4
        + 1024 * 33 * 2
        + layout.hashed_count * 32;
    (fixed + layout.match_buf + layout.match_table * 4 + hashed_count * layout.slots_each * 4)
        as u64
}

struct Predictor {
    tables: &'static Tables,
    order0: Vec<u32>,
    order1: Vec<u32>,
    hashed: Vec<HashedModel>,
    n_inputs: usize,
    match_input: usize,
    stretch_in: Vec<i32>,
    wa: Vec<i32>,
    wb: Vec<i32>,
    set_a: usize,
    set_b: usize,
    p_a: i32,
    p_b: i32,
    apm: Vec<u16>,
    apm_ctx: usize,
    apm_idx: usize,
    apm_frac: usize,
    c0: u32,
    bit_index: u8,
    prev_byte: u8,
    history: u64,
    word_hash: u64,
    match_model: Option<MatchModel>,
    idx_order0: usize,
    idx_order1: usize,
}

impl Predictor {
    fn new(level: u8, profile: u8) -> Result<Self> {
        let level = level.min(9);
        let spec = level_spec(level, profile);
        let layout = layout(level, profile);
        let tables = tables();

        let alloc = |len: usize, what: &str| -> Result<Vec<u32>> {
            let mut v = Vec::new();
            v.try_reserve_exact(len).map_err(|_| {
                KratError::Codec(format!(
                    "not enough memory for {what} ({} MiB requested); try a lower KGB level",
                    len * 4 / MB
                ))
            })?;
            v.resize(len, STATE_INIT);
            Ok(v)
        };

        let order0 = alloc(256, "the order-0 table")?;
        let order1 = alloc(65536, "the order-1 table")?;
        let mut hashed = Vec::new();
        let mut push_model = |kind: ModelKind, seed: u64| -> Result<()> {
            let table = alloc(layout.slots_each, "a context table")?;
            hashed.push(HashedModel {
                kind,
                table,
                seed,
                index: usize::MAX,
            });
            Ok(())
        };
        for &order in spec.orders {
            push_model(ModelKind::Order(order), splitmix64(0x1000 + order as u64))?;
        }
        if spec.word {
            push_model(ModelKind::Word, splitmix64(0x2000))?;
        }
        if spec.sparse {
            push_model(ModelKind::Sparse, splitmix64(0x3000))?;
        }

        let n_model_inputs = 2 + hashed.len() + usize::from(spec.match_model);
        let n_inputs = n_model_inputs + 1;
        let match_input = if spec.match_model {
            n_model_inputs - 1
        } else {
            usize::MAX
        };
        let mut match_model = None;
        if spec.match_model {
            match_model = Some(MatchModel::new(layout.match_buf, layout.match_table)?);
        }

        let weight_init = (65536 / n_inputs.max(1) as i32).max(1);
        let wa = vec![weight_init; 256 * n_inputs];
        let wb = vec![weight_init; 256 * n_inputs];

        let mut apm = Vec::new();
        apm.try_reserve_exact(1024 * 33)
            .map_err(|_| KratError::Codec("not enough memory for the SSE table".into()))?;
        for _ctx in 0..1024 {
            for i in 0..33 {
                apm.push(((i * 65535) / 32) as u16);
            }
        }

        Ok(Self {
            tables,
            order0,
            order1,
            hashed,
            n_inputs,
            match_input,
            stretch_in: vec![0; n_inputs],
            wa,
            wb,
            set_a: 0,
            set_b: 0,
            p_a: 2048,
            p_b: 2048,
            apm,
            apm_ctx: 0,
            apm_idx: 0,
            apm_frac: 0,
            c0: 1,
            bit_index: 0,
            prev_byte: 0,
            history: 0,
            word_hash: 0,
            match_model,
            idx_order0: 0,
            idx_order1: 0,
        })
    }

    #[inline(always)]
    fn squash(&self, value: i32) -> i32 {
        let idx = (value.clamp(-2048, 2047) + 2048) as usize;
        self.tables.squash[idx] as i32
    }

    #[inline(always)]
    fn stretch_state(&self, state: u32) -> i32 {
        let p = (state >> 20) as usize;
        self.tables.stretch[p.min(4095)] as i32
    }

    fn predict(&mut self) -> usize {
        let c0 = self.c0;
        let prev_byte = self.prev_byte;
        let history = self.history;
        let word_hash = self.word_hash;
        let tables = self.tables;

        self.idx_order0 = c0 as usize;
        self.idx_order1 = ((prev_byte as usize) << 8) | c0 as usize;
        let st0 = self.stretch_state(self.order0[self.idx_order0]);
        let st1 = self.stretch_state(self.order1[self.idx_order1]);
        self.stretch_in[0] = st0;
        self.stretch_in[1] = st1;

        let c0_shifted = (c0 as u64).wrapping_mul(0x9e3779b97f4a7c15);
        for (i, model) in self.hashed.iter_mut().enumerate() {
            let (key, skip) = match model.kind {
                ModelKind::Order(2) => {
                    let key = ((history & 0xffff) << 8) | c0 as u64;
                    (splitmix64(key ^ model.seed), false)
                }
                ModelKind::Order(3) => {
                    let key = ((history & 0xffffff) << 8) | c0 as u64;
                    (splitmix64(key ^ model.seed), false)
                }
                ModelKind::Order(n) => {
                    let mask = if n >= 8 {
                        u64::MAX
                    } else {
                        (1u64 << (8 * n as u32)) - 1
                    };
                    (
                        splitmix64((history & mask) ^ c0_shifted ^ model.seed),
                        false,
                    )
                }
                ModelKind::Word => {
                    if word_hash == 0 {
                        (0, true)
                    } else {
                        (splitmix64(word_hash ^ c0_shifted ^ model.seed), false)
                    }
                }
                ModelKind::Sparse => {
                    let b2 = (history >> 8) & 0xff;
                    let b4 = (history >> 24) & 0xff;
                    let key = (b2 << 16) | (b4 << 8) | c0 as u64;
                    (splitmix64(key ^ model.seed), false)
                }
            };
            if skip {
                model.index = usize::MAX;
                self.stretch_in[2 + i] = 0;
            } else {
                let idx = fast_range(key, model.table.len());
                model.index = idx;
                let p = (model.table[idx] >> 20) as usize;
                self.stretch_in[2 + i] = tables.stretch[p.min(4095)] as i32;
            }
        }

        if let Some(m) = &self.match_model {
            let mut st = 0i32;
            if m.len > 0 {
                let expected_byte = m.predicted;
                let processed = self.bit_index as u32;
                let partial = c0 - (1u32 << processed);
                let consistent = if processed == 0 {
                    true
                } else {
                    (expected_byte as u32 >> (8 - processed)) == partial
                };
                if consistent {
                    let expected_bit = (expected_byte >> (7 - processed)) & 1;
                    let denom = m.len as i32 + 2;
                    let p = if expected_bit == 1 {
                        4096 - 4096 / denom
                    } else {
                        4096 / denom
                    };
                    st = tables.stretch[p.clamp(1, 4095) as usize] as i32;
                }
            }
            self.stretch_in[self.match_input] = st;
        }
        let bias_index = self.n_inputs - 1;
        self.stretch_in[bias_index] = 256;

        self.set_a = (c0 as usize) & 0xff;
        self.set_b = prev_byte as usize;

        let n = self.n_inputs;
        let wa_row = &self.wa[self.set_a * n..(self.set_a + 1) * n];
        let wb_row = &self.wb[self.set_b * n..(self.set_b + 1) * n];
        let stretch_in = &self.stretch_in;
        let mut dot_a: i64 = 0;
        let mut dot_b: i64 = 0;
        for (i, &st) in stretch_in.iter().enumerate() {
            let x = st as i64;
            dot_a += wa_row[i] as i64 * x;
            dot_b += wb_row[i] as i64 * x;
        }
        let p_a = self.squash((dot_a >> 16) as i32);
        let p_b = self.squash((dot_b >> 16) as i32);
        self.p_a = p_a;
        self.p_b = p_b;
        let p_mix = ((p_a + p_b) >> 1).clamp(1, 4095);

        self.apm_ctx = ((c0 as usize) & 0xff) | (((prev_byte as usize) >> 6) << 8);
        let scaled = p_mix as usize * 32;
        let mut idx = scaled >> 12;
        if idx > 31 {
            idx = 31;
        }
        let frac = (scaled & 0xfff) >> 5;
        self.apm_idx = idx;
        self.apm_frac = frac;
        let base = self.apm_ctx * 33;
        let v0 = self.apm[base + idx] as i32;
        let v1 = self.apm[base + idx + 1] as i32;
        let p16 = v0 + (((v1 - v0) * frac as i32) >> 7);
        let p_sse = (p16 >> 4).clamp(1, 4095);
        let p_final = ((3 * p_sse + p_mix + 2) >> 2).clamp(1, 4095);
        p_final as usize
    }

    fn update(&mut self, bit: u8) {
        let y12 = (bit as i32) << 12;
        let n = self.n_inputs;
        let base_a = self.set_a * n;
        let base_b = self.set_b * n;
        let err_a = y12 - self.p_a;
        let err_b = y12 - self.p_b;
        let wa = &mut self.wa;
        let wb = &mut self.wb;
        let stretch_in = &self.stretch_in;
        for (i, &st) in stretch_in.iter().take(n).enumerate() {
            let idx_a = base_a + i;
            let delta_a = (err_a * st) >> MIX_SHIFT;
            let w_a = wa[idx_a] + delta_a;
            wa[idx_a] = w_a.clamp(-WEIGHT_LIMIT, WEIGHT_LIMIT);
            let idx_b = base_b + i;
            let delta_b = (err_b * st) >> MIX_SHIFT;
            let w_b = wb[idx_b] + delta_b;
            wb[idx_b] = w_b.clamp(-WEIGHT_LIMIT, WEIGHT_LIMIT);
        }

        let target: i32 = if bit == 1 { 65535 } else { 0 };
        let base = self.apm_ctx * 33;
        let idx = self.apm_idx;
        let frac = self.apm_frac;
        for (k, weight) in [(idx, 128 - frac), (idx + 1, frac)] {
            if weight == 0 {
                continue;
            }
            let pos = base + k;
            let v = self.apm[pos] as i32;
            let delta = ((target - v) * weight as i32) >> 11;
            self.apm[pos] = (v + delta).clamp(1, 65535) as u16;
        }

        let recip = &self.tables.recip;
        update_state(&mut self.order0[self.idx_order0], bit, recip);
        update_state(&mut self.order1[self.idx_order1], bit, recip);
        for model in &mut self.hashed {
            if model.index != usize::MAX {
                update_state(&mut model.table[model.index], bit, recip);
            }
        }

        self.c0 = (self.c0 << 1) | bit as u32;
        self.bit_index += 1;
        if self.bit_index == 8 {
            let byte = (self.c0 & 0xff) as u8;
            self.finish_byte(byte);
            self.c0 = 1;
            self.bit_index = 0;
        }
    }

    fn finish_byte(&mut self, byte: u8) {
        self.history = (self.history << 8) | byte as u64;
        self.prev_byte = byte;
        if is_word_byte(byte) {
            self.word_hash = self.word_hash.rotate_left(7)
                ^ (byte.to_ascii_lowercase() as u64).wrapping_mul(0x9e3779b97f4a7c15);
        } else {
            self.word_hash = 0;
        }
        let history = self.history;
        if let Some(m) = &mut self.match_model {
            m.finish_byte(byte, history);
        }
    }
}

pub struct CmEncoder<W: Write> {
    predictor: Predictor,
    low: u32,
    high: u32,
    out: BufWriter<W>,
}

impl<W: Write> CmEncoder<W> {
    pub fn new(out: W, level: u8) -> Result<Self> {
        Self::new_profile(out, level, 0)
    }

    pub fn new_profile(out: W, level: u8, profile: u8) -> Result<Self> {
        let predictor = Predictor::new(level, profile)?;
        Ok(Self {
            predictor,
            low: 0,
            high: u32::MAX,
            out: BufWriter::with_capacity(IO_BUF, out),
        })
    }

    #[inline(always)]
    fn encode_bit(&mut self, bit: u8) -> Result<()> {
        let p = self.predictor.predict() as u32;
        let range = self.high - self.low;
        let mid = self.low + ((range >> 12) * p);
        if bit == 1 {
            self.high = mid;
        } else {
            self.low = mid + 1;
        }
        while (self.low ^ self.high) & 0xff00_0000 == 0 {
            let out_byte = (self.high >> 24) as u8;
            self.out.write_all(&[out_byte])?;
            self.low <<= 8;
            self.high = (self.high << 8) | 0xff;
        }
        self.predictor.update(bit);
        Ok(())
    }

    pub fn compress(&mut self, data: &[u8]) -> Result<()> {
        for &byte in data {
            for shift in (0..8).rev() {
                self.encode_bit((byte >> shift) & 1)?;
            }
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<W> {
        self.out.write_all(&self.low.to_be_bytes())?;
        self.out.flush()?;
        self.out
            .into_inner()
            .map_err(|e| KratError::Io(e.into_error()))
    }
}

pub struct CmDecoder<R: Read> {
    predictor: Predictor,
    low: u32,
    high: u32,
    x: u32,
    input: BufReader<R>,
}

impl<R: Read> CmDecoder<R> {
    pub fn new(input: R, level: u8) -> Result<Self> {
        Self::new_profile(input, level, 0)
    }

    pub fn new_profile(input: R, level: u8, profile: u8) -> Result<Self> {
        let mut input = BufReader::with_capacity(IO_BUF, input);
        let predictor = Predictor::new(level, profile)?;
        let mut x = 0u32;
        for _ in 0..4 {
            x = (x << 8) | next_decoder_byte(&mut input)? as u32;
        }
        Ok(Self {
            predictor,
            low: 0,
            high: u32::MAX,
            x,
            input,
        })
    }

    #[inline(always)]
    fn decode_bit(&mut self) -> Result<u8> {
        let p = self.predictor.predict() as u32;
        let range = self.high - self.low;
        let mid = self.low + ((range >> 12) * p);
        let bit = if self.x <= mid { 1u8 } else { 0u8 };
        if bit == 1 {
            self.high = mid;
        } else {
            self.low = mid + 1;
        }
        while (self.low ^ self.high) & 0xff00_0000 == 0 {
            self.low <<= 8;
            self.high = (self.high << 8) | 0xff;
            let b = next_decoder_byte(&mut self.input)?;
            self.x = (self.x << 8) | b as u32;
        }
        self.predictor.update(bit);
        Ok(bit)
    }

    pub fn decompress(&mut self, out: &mut [u8]) -> Result<()> {
        for slot in out.iter_mut() {
            let mut byte = 0u8;
            for _ in 0..8 {
                byte = (byte << 1) | self.decode_bit()?;
            }
            *slot = byte;
        }
        Ok(())
    }

    pub fn skip(&mut self, mut count: u64) -> Result<()> {
        let mut buf = [0u8; 16 * 1024];
        while count > 0 {
            let take = count.min(buf.len() as u64) as usize;
            self.decompress(&mut buf[..take])?;
            count -= take as u64;
        }
        Ok(())
    }
}

fn next_decoder_byte<R: Read>(input: &mut R) -> Result<u8> {
    let mut byte = [0u8; 1];
    loop {
        match input.read(&mut byte) {
            Ok(0) => return Ok(0),
            Ok(_) => return Ok(byte[0]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(KratError::Io(e)),
        }
    }
}
