//! MediaTek MT1809 two-level static Huffman table parser (502 x uint16_le = 1004 bytes).
//!
//! Layout at Flash 0x007F4C..0x008338:
//! - Entries 0..128   : 7-bit Level-1 lookup table
//! - Entries 128..502 : Level-2 tree nodes (base pointer offset = 0x19E)
//! - Symbols 0..286   : 0x000..0x0FF literals, 0x100 EOB, 0x101..0x11D DEFLATE match lengths

pub const NUM_SYMBOLS: usize = 286;
const L2_BASE_OFFSET: u16 = 0x19E;

#[derive(Clone, Copy, Debug, Default)]
pub struct HuffCode {
    /// Code bits stored MSB-first in the lowest `len` bits.
    pub bits: u32,
    pub len: u8,
}

#[derive(Clone, Copy, Debug)]
struct TrieNode {
    children: [i16; 2],
    sym: i16, // >= 0 if leaf
}

impl Default for TrieNode {
    fn default() -> Self {
        Self {
            children: [-1, -1],
            sym: -1,
        }
    }
}

pub struct HuffmanCodec {
    encode: [HuffCode; NUM_SYMBOLS],
    trie: Vec<TrieNode>,
}

impl HuffmanCodec {
    pub fn from_table_bytes(tbl_bytes: &[u8]) -> Result<Self, String> {
        if tbl_bytes.len() < 256 || tbl_bytes.len() % 2 != 0 {
            return Err(format!("Invalid Huffman table length: {}", tbl_bytes.len()));
        }
        let u16s: Vec<u16> = tbl_bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();

        let mut encode = [HuffCode::default(); NUM_SYMBOLS];
        let mut seen = [false; NUM_SYMBOLS];

        // Parse Level-1 (entries 0..128)
        let mut l1_ptrs: Vec<(usize, u16)> = Vec::new();
        let mut i = 0usize;
        while i < 128 {
            let v = u16s[i];
            let mut cnt = 1usize;
            while i + cnt < 128 && u16s[i + cnt] == v {
                cnt += 1;
            }
            let clen = ((v >> 10) & 7) as u8;
            let sym_or_ptr = v & 0x3FF;
            if cnt == 1 && sym_or_ptr >= L2_BASE_OFFSET {
                l1_ptrs.push((i, sym_or_ptr));
            } else {
                let sym = sym_or_ptr as usize;
                if sym >= NUM_SYMBOLS {
                    return Err(format!("L1 symbol out of range: 0x{sym:X}"));
                }
                let bits = (i as u32) >> (7 - clen);
                encode[sym] = HuffCode { bits, len: clen };
                seen[sym] = true;
            }
            i += cnt;
        }

        // Traverse Level-2 tree
        fn traverse(
            u16s: &[u16],
            node_idx: usize,
            prefix_bits: u32,
            prefix_len: u8,
            nbits_branch: u8,
            encode: &mut [HuffCode; NUM_SYMBOLS],
            seen: &mut [bool; NUM_SYMBOLS],
        ) -> Result<(), String> {
            let n_children = 1usize << nbits_branch;
            for c in 0..n_children {
                let ci = node_idx + c;
                if ci >= u16s.len() {
                    return Err(format!("L2 node index out of bounds: {ci}"));
                }
                let v = u16s[ci];
                let child_bits = (prefix_bits << nbits_branch) | (c as u32);
                let child_len = prefix_len + nbits_branch;
                let tag = (v >> 10) as u8;
                let val = v & 0x3FF;
                if tag == 0 {
                    let sym = val as usize;
                    if sym >= NUM_SYMBOLS {
                        return Err(format!("L2 symbol out of range: 0x{sym:X}"));
                    }
                    encode[sym] = HuffCode {
                        bits: child_bits,
                        len: child_len,
                    };
                    seen[sym] = true;
                } else {
                    if val < L2_BASE_OFFSET {
                        return Err(format!("Invalid L2 pointer: 0x{val:X}"));
                    }
                    let next_idx = (val - L2_BASE_OFFSET) as usize + 128;
                    traverse(u16s, next_idx, child_bits, child_len, tag, encode, seen)?;
                }
            }
            Ok(())
        }

        for (slot, ptr) in l1_ptrs {
            let next_idx = (ptr - L2_BASE_OFFSET) as usize + 128;
            traverse(&u16s, next_idx, slot as u32, 7, 1, &mut encode, &mut seen)?;
        }

        let missing = seen.iter().filter(|&&x| !x).count();
        if missing != 0 {
            return Err(format!("Huffman table incomplete: {missing} symbols missing"));
        }

        // Build binary decode trie
        let mut trie = vec![TrieNode::default()];
        for (sym, code) in encode.iter().enumerate() {
            let mut cur = 0usize;
            for shift in (0..code.len).rev() {
                let bit = ((code.bits >> shift) & 1) as usize;
                let next = trie[cur].children[bit];
                if next < 0 {
                    let new_idx = trie.len() as i16;
                    trie.push(TrieNode::default());
                    trie[cur].children[bit] = new_idx;
                    cur = new_idx as usize;
                } else {
                    cur = next as usize;
                }
            }
            trie[cur].sym = sym as i16;
        }

        Ok(Self { encode, trie })
    }

    #[inline]
    pub fn encode_sym(&self, sym: usize) -> HuffCode {
        self.encode[sym]
    }

    /// Decodes one symbol from an MSB-first bitstream reader.
    #[inline]
    pub fn decode_sym(&self, data: &[u8], bit_pos: &mut usize) -> Result<u16, String> {
        let total_bits = data.len() * 8;
        let mut cur = 0usize;
        while self.trie[cur].sym < 0 {
            if *bit_pos >= total_bits {
                return Err("Unexpected EOF while decoding Huffman symbol".to_string());
            }
            let byte = data[*bit_pos >> 3];
            let bit = ((byte >> (7 - (*bit_pos & 7))) & 1) as usize;
            *bit_pos += 1;
            let next = self.trie[cur].children[bit];
            if next < 0 {
                return Err(format!("Invalid Huffman bit sequence at bit {}", *bit_pos));
            }
            cur = next as usize;
        }
        Ok(self.trie[cur].sym as u16)
    }
}
