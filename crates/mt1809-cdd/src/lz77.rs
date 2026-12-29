//! Extended RFC 1951 DEFLATE-style LZ77 sub-block decompressor and compressor
//! for MediaTek MT1809 CDD\x09 (1024-byte pages, 32 KB preset dictionary,
//! MSB-first extra bits, distance codes 0..31).

use crate::crc8::subblock_crc8;
use crate::huffman::HuffmanCodec;

pub const SUBBLOCK_RAW_SIZE: usize = 1024;
pub const PRESET_DICT_SIZE: usize = 32768;
pub const MAX_MATCH_LEN: usize = 258;
pub const MIN_MATCH_LEN: usize = 3;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];

const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];

const DIST_BASE: [u32; 32] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577, 32769, 49153,
];

const DIST_EXTRA: [u8; 32] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13, 14, 14,
];

#[inline]
fn read_bits_msb(data: &[u8], bit_pos: &mut usize, count: u8) -> Result<u32, String> {
    if count == 0 {
        return Ok(0);
    }
    let total_bits = data.len() * 8;
    if *bit_pos + (count as usize) > total_bits {
        return Err(format!(
            "Unexpected EOF reading {count} bits at bit {}",
            *bit_pos
        ));
    }
    let mut val = 0u32;
    for _ in 0..count {
        let byte = data[*bit_pos >> 3];
        let bit = ((byte >> (7 - (*bit_pos & 7))) & 1) as u32;
        val = (val << 1) | bit;
        *bit_pos += 1;
    }
    Ok(val)
}

struct BitWriter {
    buf: Vec<u8>,
    cur: u8,
    nbits: u8,
}

impl BitWriter {
    fn new(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
            cur: 0,
            nbits: 0,
        }
    }

    #[inline]
    fn write_bits_msb(&mut self, bits: u32, count: u8) {
        for shift in (0..count).rev() {
            let bit = ((bits >> shift) & 1) as u8;
            self.cur = (self.cur << 1) | bit;
            self.nbits += 1;
            if self.nbits == 8 {
                self.buf.push(self.cur);
                self.cur = 0;
                self.nbits = 0;
            }
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.nbits > 0 {
            self.buf.push(self.cur << (8 - self.nbits));
        }
        self.buf
    }
}

#[inline]
fn encode_length(len: usize) -> (usize, u8, u32) {
    debug_assert!((MIN_MATCH_LEN..=MAX_MATCH_LEN).contains(&len));
    if len == 258 {
        return (0x11D, 0, 0);
    }
    // Binary/linear search over 28 entries
    let l16 = len as u16;
    let mut lo = 0usize;
    let mut hi = 28usize;
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if LEN_BASE[mid] <= l16 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (0x101 + lo, LEN_EXTRA[lo], (l16 - LEN_BASE[lo]) as u32)
}

#[inline]
fn encode_distance(dist: usize) -> (u32, u8, u32) {
    debug_assert!((1..=65536).contains(&dist));
    let d32 = dist as u32;
    let mut lo = 0usize;
    let mut hi = 32usize;
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if DIST_BASE[mid] <= d32 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo as u32, DIST_EXTRA[lo], d32 - DIST_BASE[lo])
}

/// Decompresses a single 1 KB sub-block (including CRC-8 verification).
pub fn decode_subblock(
    blk: &[u8],
    sub_idx: usize,
    huff: &HuffmanCodec,
    preset_win: &[u8],
    verify_crc: bool,
) -> Result<Vec<u8>, String> {
    if blk.is_empty() {
        return Ok(vec![0xFFu8; SUBBLOCK_RAW_SIZE]);
    }
    let expected_crc = blk[0];
    let stream = &blk[1..];
    let mut bit_pos = 0usize;

    let mut win = Vec::with_capacity(preset_win.len() + SUBBLOCK_RAW_SIZE);
    win.extend_from_slice(preset_win);
    let out_start = win.len();

    loop {
        let sym = huff.decode_sym(stream, &mut bit_pos)?;
        if sym < 0x100 {
            win.push(sym as u8);
        } else if sym == 0x100 {
            break;
        } else {
            let li = (sym - 0x101) as usize;
            if li >= LEN_BASE.len() {
                return Err(format!("Invalid length symbol 0x{sym:X}"));
            }
            let eb = LEN_EXTRA[li];
            let ex = read_bits_msb(stream, &mut bit_pos, eb)?;
            let mlen = (LEN_BASE[li] as usize) + (ex as usize);

            let dc = read_bits_msb(stream, &mut bit_pos, 5)? as usize;
            if dc >= DIST_BASE.len() {
                return Err(format!("Invalid distance code {dc}"));
            }
            let deb = DIST_EXTRA[dc];
            let dex = read_bits_msb(stream, &mut bit_pos, deb)?;
            let dist = (DIST_BASE[dc] as usize) + (dex as usize);

            if dist > win.len() {
                return Err(format!(
                    "Sub-block {sub_idx}: distance {dist} exceeds window {}",
                    win.len()
                ));
            }
            for _ in 0..mlen {
                let b = win[win.len() - dist];
                win.push(b);
            }
        }
        if win.len() - out_start > SUBBLOCK_RAW_SIZE {
            return Err(format!(
                "Sub-block {sub_idx}: decoded output exceeds {SUBBLOCK_RAW_SIZE} bytes"
            ));
        }
    }

    let out = win[out_start..].to_vec();
    if out.len() != SUBBLOCK_RAW_SIZE {
        return Err(format!(
            "Sub-block {sub_idx}: decoded length {} != {SUBBLOCK_RAW_SIZE}",
            out.len()
        ));
    }
    if verify_crc {
        let calc = subblock_crc8(sub_idx, &out);
        if calc != expected_crc {
            return Err(format!(
                "Sub-block {sub_idx}: CRC-8 mismatch (file=0x{expected_crc:02X}, calc=0x{calc:02X})"
            ));
        }
    }
    Ok(out)
}

/// Pre-indexed hash table over a 32 KB preset dictionary for fast LZ77 encoding.
pub struct PresetDictIndex {
    dict: Vec<u8>,
    head: Vec<i32>,
    prev: Vec<i32>,
}

const HASH_BITS: usize = 15;
const HASH_SIZE: usize = 1 << HASH_BITS;
const HASH_MASK: usize = HASH_SIZE - 1;

#[inline]
fn hash3(b0: u8, b1: u8, b2: u8) -> usize {
    (((b0 as usize) << 10) ^ ((b1 as usize) << 5) ^ (b2 as usize)) & HASH_MASK
}

/// Compression strategy for `recompress_firmware`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompressionMode {
    /// Maximum compatibility: pure greedy longest-match (nearest distance on tie),
    /// matching MediaTek's official MT1809 CDD\x09 compressor.
    Compat,
    /// Smaller output (~19 KB smaller): Huffman-bit-cost-aware lazy LZ77.
    Compact,
}

impl PresetDictIndex {
    pub fn new(dict: &[u8]) -> Self {
        let mut head = vec![-1i32; HASH_SIZE];
        let mut prev = vec![-1i32; dict.len() + SUBBLOCK_RAW_SIZE];
        if dict.len() >= 3 {
            for i in 0..=(dict.len() - 3) {
                let h = hash3(dict[i], dict[i + 1], dict[i + 2]);
                prev[i] = head[h];
                head[h] = i as i32;
            }
        }
        Self {
            dict: dict.to_vec(),
            head,
            prev,
        }
    }

    /// Compresses one 1024-byte raw page using the selected `CompressionMode`,
    /// returning `[crc8_byte, compressed_bitstream...]`.
    pub fn encode_subblock(
        &self,
        raw_page: &[u8],
        sub_idx: usize,
        huff: &HuffmanCodec,
        mode: CompressionMode,
    ) -> Result<Vec<u8>, String> {
        match mode {
            CompressionMode::Compat => self.encode_greedy(raw_page, sub_idx, huff, false),
            CompressionMode::Compact => self.encode_subblock_compact(raw_page, sub_idx, huff),
        }
    }

    /// MT1887 A814 uses a shorter history and one step of lazy matching.
    pub fn encode_subblock_a814(
        &self,
        raw_page: &[u8],
        sub_idx: usize,
        huff: &HuffmanCodec,
    ) -> Result<Vec<u8>, String> {
        self.encode_greedy(raw_page, sub_idx, huff, true)
    }

    fn encode_greedy(
        &self,
        raw_page: &[u8],
        sub_idx: usize,
        huff: &HuffmanCodec,
        a814: bool,
    ) -> Result<Vec<u8>, String> {
        if raw_page.len() != SUBBLOCK_RAW_SIZE {
            return Err(format!(
                "Expected {SUBBLOCK_RAW_SIZE}-byte page, got {}",
                raw_page.len()
            ));
        }

        let dict_len = self.dict.len();
        let mut buf = Vec::with_capacity(dict_len + SUBBLOCK_RAW_SIZE);
        buf.extend_from_slice(&self.dict);
        buf.extend_from_slice(raw_page);

        let mut head = self.head.clone();
        let mut prev = self.prev.clone();

        if dict_len >= 2 {
            for i in (dict_len - 2)..dict_len {
                if i + 2 < buf.len() {
                    let h = hash3(buf[i], buf[i + 1], buf[i + 2]);
                    prev[i] = head[h];
                    head[h] = i as i32;
                }
            }
        }

        let end = buf.len();
        let mut bw = BitWriter::new(SUBBLOCK_RAW_SIZE);
        let mut pos = dict_len;

        let max_distance = if a814 { 19 * 1024 } else { 65536 };
        let longest = |pos: usize, head: &[i32], prev: &[i32]| {
            let mut best_len = 0usize;
            let mut best_dist = 0usize;

            if pos + MIN_MATCH_LEN <= end {
                let max_len = (end - pos).min(MAX_MATCH_LEN);
                let h = hash3(buf[pos], buf[pos + 1], buf[pos + 2]);
                let mut cur = head[h];
                // Hash chain is ordered from largest index (nearest dist) to smallest index,
                // so strict `mlen > best_len` naturally breaks ties by nearest distance.
                while cur >= 0 {
                    let mpos = cur as usize;
                    let dist = pos - mpos;
                    if dist > max_distance {
                        break;
                    }
                    if buf[mpos] == buf[pos]
                        && buf[mpos + 1] == buf[pos + 1]
                        && buf[mpos + 2] == buf[pos + 2]
                    {
                        let mut mlen = 3usize;
                        while mlen < max_len && buf[mpos + mlen] == buf[pos + mlen] {
                            mlen += 1;
                        }
                        if mlen > best_len {
                            best_len = mlen;
                            best_dist = dist;
                            if mlen == max_len {
                                break;
                            }
                        }
                    }
                    cur = prev[mpos];
                }
            }

            (best_len, best_dist)
        };

        let mut pending = None;
        while pos < end {
            let committed = pending.is_some();
            let (mut best_len, best_dist) =
                pending.take().unwrap_or_else(|| longest(pos, &head, &prev));
            // Insert this position before lookahead so a run at distance one is visible.
            if pos + MIN_MATCH_LEN <= end {
                let h = hash3(buf[pos], buf[pos + 1], buf[pos + 2]);
                prev[pos] = head[h];
                head[h] = pos as i32;
            }
            if a814 && !committed && best_len >= MIN_MATCH_LEN {
                let next = longest(pos + 1, &head, &prev);
                if prefer_next_a814((best_len, best_dist), next) {
                    pending = Some(next);
                    best_len = 0;
                }
            }

            if best_len >= MIN_MATCH_LEN {
                let (lsym, leb, lex) = encode_length(best_len);
                let lc = huff.encode_sym(lsym);
                bw.write_bits_msb(lc.bits, lc.len);
                bw.write_bits_msb(lex, leb);

                let (dc, deb, dex) = encode_distance(best_dist);
                bw.write_bits_msb(dc, 5);
                bw.write_bits_msb(dex, deb);

                for k in 1..best_len {
                    let p = pos + k;
                    if p + 2 < end {
                        let h = hash3(buf[p], buf[p + 1], buf[p + 2]);
                        prev[p] = head[h];
                        head[h] = p as i32;
                    }
                }
                pos += best_len;
            } else {
                let c = huff.encode_sym(buf[pos] as usize);
                bw.write_bits_msb(c.bits, c.len);
                pos += 1;
            }
        }

        let eob = huff.encode_sym(0x100);
        bw.write_bits_msb(eob.bits, eob.len);

        let stream = bw.finish();
        let total_len = 1 + stream.len();
        if total_len > 0x7FF {
            return Err(format!(
                "Sub-block {sub_idx}: compressed size {total_len} exceeds 11-bit limit (2047)"
            ));
        }

        let mut out = Vec::with_capacity(total_len);
        out.push(subblock_crc8(sub_idx, raw_page));
        out.extend_from_slice(&stream);
        Ok(out)
    }

    /// Compresses one 1024-byte raw page using cost-aware lazy LZ77 + static Huffman,
    /// returning `[crc8_byte, compressed_bitstream...]`.
    fn encode_subblock_compact(
        &self,
        raw_page: &[u8],
        sub_idx: usize,
        huff: &HuffmanCodec,
    ) -> Result<Vec<u8>, String> {
        if raw_page.len() != SUBBLOCK_RAW_SIZE {
            return Err(format!(
                "Expected {SUBBLOCK_RAW_SIZE}-byte page, got {}",
                raw_page.len()
            ));
        }

        let dict_len = self.dict.len();
        let mut buf = Vec::with_capacity(dict_len + SUBBLOCK_RAW_SIZE);
        buf.extend_from_slice(&self.dict);
        buf.extend_from_slice(raw_page);

        // Local overlay on top of the preset hash chains (fast: only touches buckets we insert into)
        let mut head = self.head.clone();
        let mut prev = self.prev.clone();

        // Also bridge the last 2 bytes of dict into the first 2 bytes of raw_page
        if dict_len >= 2 {
            for i in (dict_len - 2)..dict_len {
                if i + 2 < buf.len() {
                    let h = hash3(buf[i], buf[i + 1], buf[i + 2]);
                    prev[i] = head[h];
                    head[h] = i as i32;
                }
            }
        }

        let end = buf.len();
        let max_chain = 64usize;

        // Helper: find best cost-saving match at position `pos`
        let find_best = |pos: usize, head: &[i32], prev: &[i32]| -> (usize, usize, i32) {
            if pos + MIN_MATCH_LEN > end {
                return (0, 0, 0);
            }
            let max_len = (end - pos).min(MAX_MATCH_LEN);
            let h = hash3(buf[pos], buf[pos + 1], buf[pos + 2]);
            let mut cur = head[h];
            let mut best_len = 0usize;
            let mut best_dist = 0usize;
            let mut best_gain = 0i32; // literal_bits - match_bits

            // Precompute cumulative literal bit cost for quick gain comparison
            let mut lit_cum = [0i32; MAX_MATCH_LEN + 1];
            for k in 0..max_len {
                lit_cum[k + 1] = lit_cum[k] + (huff.encode_sym(buf[pos + k] as usize).len as i32);
            }

            let mut steps = 0usize;
            while cur >= 0 && steps < max_chain {
                let mpos = cur as usize;
                let dist = pos - mpos;
                if dist == 0 || dist > 65536 {
                    break;
                }
                if buf[mpos] == buf[pos]
                    && buf[mpos + 1] == buf[pos + 1]
                    && buf[mpos + 2] == buf[pos + 2]
                {
                    let mut mlen = 3usize;
                    while mlen < max_len && buf[mpos + mlen] == buf[pos + mlen] {
                        mlen += 1;
                    }
                    let (lsym, leb, _) = encode_length(mlen);
                    let (_, deb, _) = encode_distance(dist);
                    let match_bits =
                        (huff.encode_sym(lsym).len as i32) + (leb as i32) + 5 + (deb as i32);
                    let gain = lit_cum[mlen] - match_bits;
                    if gain > best_gain {
                        best_gain = gain;
                        best_len = mlen;
                        best_dist = dist;
                        if mlen == max_len && dist == 1 {
                            break;
                        }
                    }
                }
                cur = prev[mpos];
                steps += 1;
            }
            (best_len, best_dist, best_gain)
        };

        let mut bw = BitWriter::new(SUBBLOCK_RAW_SIZE);
        let mut pos = dict_len;

        while pos < end {
            let (mlen, mdist, mgain) = find_best(pos, &head, &prev);

            // Insert current pos into hash chain
            if pos + 2 < end {
                let h = hash3(buf[pos], buf[pos + 1], buf[pos + 2]);
                prev[pos] = head[h];
                head[h] = pos as i32;
            }

            if mlen >= MIN_MATCH_LEN && mgain > 0 {
                // Lazy check: would skipping 1 literal yield a strictly better net gain?
                if pos + 1 < end && mlen < MAX_MATCH_LEN {
                    let (nlen, _, ngain) = find_best(pos + 1, &head, &prev);
                    if nlen > mlen && ngain > mgain + 2 {
                        let c = huff.encode_sym(buf[pos] as usize);
                        bw.write_bits_msb(c.bits, c.len);
                        pos += 1;
                        continue;
                    }
                }

                let (lsym, leb, lex) = encode_length(mlen);
                let lc = huff.encode_sym(lsym);
                bw.write_bits_msb(lc.bits, lc.len);
                bw.write_bits_msb(lex, leb);

                let (dc, deb, dex) = encode_distance(mdist);
                bw.write_bits_msb(dc, 5);
                bw.write_bits_msb(dex, deb);

                // Insert remaining matched positions into hash chain
                for k in 1..mlen {
                    let p = pos + k;
                    if p + 2 < end {
                        let h = hash3(buf[p], buf[p + 1], buf[p + 2]);
                        prev[p] = head[h];
                        head[h] = p as i32;
                    }
                }
                pos += mlen;
            } else {
                let c = huff.encode_sym(buf[pos] as usize);
                bw.write_bits_msb(c.bits, c.len);
                pos += 1;
            }
        }

        // Write EOB symbol 0x100
        let eob = huff.encode_sym(0x100);
        bw.write_bits_msb(eob.bits, eob.len);

        let stream = bw.finish();
        let total_len = 1 + stream.len();
        if total_len > 0x7FF {
            return Err(format!(
                "Sub-block {sub_idx}: compressed size {total_len} exceeds 11-bit limit (2047)"
            ));
        }

        let mut out = Vec::with_capacity(total_len);
        out.push(subblock_crc8(sub_idx, raw_page));
        out.extend_from_slice(&stream);
        Ok(out)
    }
}

// Empirical thresholds from the stock A814 stream. A local match is cheaper
// than one in the distant dictionary. After deferring, take the next match
// unconditionally rather than looking ahead again.
fn prefer_next_a814((len, dist): (usize, usize), (next_len, next_dist): (usize, usize)) -> bool {
    let required_gain = match (dist > SUBBLOCK_RAW_SIZE, next_dist) {
        (true, 1..=4) => 1,
        (false, d) if d > SUBBLOCK_RAW_SIZE => 3,
        _ => 2,
    };
    next_len >= len + required_gain
}

#[test]
fn a814_lazy_match_thresholds() {
    assert!(!prefer_next_a814((3, 10), (4, 10)));
    assert!(prefer_next_a814((3, 10), (5, 10)));
    assert!(!prefer_next_a814((3, 10), (5, 5000)));
    assert!(prefer_next_a814((3, 10), (6, 5000)));
    assert!(prefer_next_a814((3, 5000), (4, 4)));
    assert!(!prefer_next_a814((3, 5000), (4, 5)));
}
