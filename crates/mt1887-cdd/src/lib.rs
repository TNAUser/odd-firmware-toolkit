use mt1809_cdd::{
    huffman::HuffmanCodec,
    lz77::{decode_subblock, PresetDictIndex},
    IndexEntry, Mode,
};

pub use mt1809_cdd::lz77::SUBBLOCK_RAW_SIZE;

/// Compression strategy for one decoded 1 KiB sub-block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockMode {
    /// Stock A814 lazy matching.
    A814,
    /// MT1809 greedy longest match.
    Compat,
    /// Huffman cost-aware lazy matching.
    Compact,
}

/// Validated compressed byte ranges, in decoded sub-block order.
pub fn subblock_ranges(image: &[u8]) -> Result<Vec<std::ops::Range<usize>>, String> {
    let mut ranges = Vec::with_capacity(TOTAL_ENTRIES * 4);
    for entry in read_entries(image)? {
        let mut start = entry.addr as usize;
        for len in entry.lens {
            let end = start + usize::from(len);
            ranges.push(start..end);
            start = end;
        }
    }
    Ok(ranges)
}

const ROM_SIZE: usize = 0x10_0000;
const MAIN_INDEX: usize = 0xb04c;
const HUFFMAN: usize = 0xbecc;
const FIRST_DATA: usize = 0xc2b8;
const MAIN_END_FIELD: usize = 0xb020;
const WS_START: usize = 0xdc000;
const WS_END_FIELD: usize = 0xb024;
const WS_INDEX: usize = WS_START + 32;
const FIRST_WS_DATA: usize = 0xdc2e0;
const MAIN_ENTRIES: usize = 376;
const TOTAL_ENTRIES: usize = 464;
const DICT_SIZE: usize = 20 * SUBBLOCK_RAW_SIZE;

fn read_end(image: &[u8], offset: usize) -> usize {
    u32::from_be_bytes(image[offset..offset + 4].try_into().unwrap()) as usize
}

fn read_entries(image: &[u8]) -> Result<Vec<IndexEntry>, String> {
    if image.len() != ROM_SIZE
        || &image[0x3800..0x3806] != b"MT1887"
        || &image[0xf9084..0xf9088] != b"A814"
        || &image[0xb02c..0xb030] != b"CDD\x09"
        || image[WS_START..WS_START + 32] != image[0xb02c..0xb04c]
    {
        return Err("unsupported image layout".into());
    }
    let entries: Vec<_> = image[MAIN_INDEX..HUFFMAN]
        .chunks(8)
        .map(IndexEntry::from_bytes)
        .collect();
    if entries.len() != TOTAL_ENTRIES
        || image[MAIN_INDEX + MAIN_ENTRIES * 8..HUFFMAN] != image[WS_INDEX..FIRST_WS_DATA]
    {
        return Err("index lengths or mirrors differ".into());
    }

    for (region, mut cursor, end, limit) in [
        (
            &entries[..MAIN_ENTRIES],
            FIRST_DATA,
            read_end(image, MAIN_END_FIELD),
            WS_START,
        ),
        (
            &entries[MAIN_ENTRIES..],
            FIRST_WS_DATA,
            read_end(image, WS_END_FIELD),
            WS_LIMIT,
        ),
    ] {
        if end > limit {
            return Err("compressed region exceeds its partition".into());
        }
        for entry in region {
            if entry.addr as usize != cursor || entry.lens.contains(&0) {
                return Err("unexpected compressed page layout".into());
            }
            cursor += entry
                .lens
                .iter()
                .map(|&len| usize::from(len))
                .sum::<usize>();
            if cursor > end {
                return Err("compressed page extends beyond its partition".into());
            }
        }
        if cursor != end {
            return Err("index and partition end disagree".into());
        }
    }
    Ok(entries)
}

fn decode(image: &[u8], entries: &[IndexEntry], huffman: &HuffmanCodec) -> Result<Vec<u8>, String> {
    let mut raw = Vec::with_capacity(TOTAL_ENTRIES * 4 * SUBBLOCK_RAW_SIZE);
    for (index, entry) in entries.iter().enumerate() {
        let mut offset = entry.addr as usize;
        for (page, &length) in entry.lens.iter().enumerate() {
            let length = usize::from(length);
            let block = index * 4 + page;
            let dictionary = if raw.len() < DICT_SIZE {
                &[][..]
            } else {
                &raw[..DICT_SIZE]
            };
            let decoded = decode_subblock(
                &image[offset..offset + length],
                block,
                huffman,
                dictionary,
                true,
            )?;
            raw.extend_from_slice(&decoded);
            offset += length;
        }
    }
    Ok(raw)
}

// The last byte before the device data is occupied on the reference dump.
const WS_LIMIT: usize = 0xeefff;
pub const RAW_SIZE: usize = TOTAL_ENTRIES * 4 * SUBBLOCK_RAW_SIZE;

/// Decode both partitions and verify each page's CRC-8.
pub fn decompress_firmware(image: &[u8]) -> Result<Vec<u8>, String> {
    let entries = read_entries(image)?;
    let huffman = HuffmanCodec::from_table_bytes(&image[HUFFMAN..FIRST_DATA])?;
    decode(image, &entries, &huffman)
}

/// Rebuild both CDD streams from plaintext. The template supplies the static
/// codebook and bytes outside the streams. No compressed tokens are reused.
pub fn recompress_firmware(template: &[u8], raw: &[u8]) -> Result<Vec<u8>, String> {
    recompress_with_policy(template, raw, |_| BlockMode::A814)
}

/// Select an encoder for each zero-based sub-block across both partitions.
/// The policy runs once per block in ascending order on success. A different
/// mode can move subsequent blocks. Check layout constraints with subblock_ranges.
pub fn recompress_with_policy(
    template: &[u8],
    raw: &[u8],
    mut policy: impl FnMut(usize) -> BlockMode,
) -> Result<Vec<u8>, String> {
    if raw.len() != RAW_SIZE {
        return Err(format!("expected {RAW_SIZE} decoded bytes"));
    }
    read_entries(template)?;
    let huffman = HuffmanCodec::from_table_bytes(&template[HUFFMAN..FIRST_DATA])?;
    let empty = PresetDictIndex::new(&[]);
    let preset = PresetDictIndex::new(&raw[..DICT_SIZE]);
    let mut image = template.to_vec();
    for (pages, start, field, limit) in [
        (0..MAIN_ENTRIES, FIRST_DATA, MAIN_END_FIELD, WS_START),
        (
            MAIN_ENTRIES..TOTAL_ENTRIES,
            FIRST_WS_DATA,
            WS_END_FIELD,
            WS_LIMIT,
        ),
    ] {
        let old_end = read_end(template, field);
        image[start..old_end].fill(0xff);
        let mut cursor = start;
        for page in pages {
            let mut entry = IndexEntry {
                addr: cursor as u32,
                lens: [0; 4],
            };
            for (j, len) in entry.lens.iter_mut().enumerate() {
                let n = page * 4 + j;
                let offset = n * SUBBLOCK_RAW_SIZE;
                let dict = if offset < DICT_SIZE { &empty } else { &preset };
                let data = &raw[offset..offset + SUBBLOCK_RAW_SIZE];
                let block = match policy(n) {
                    BlockMode::A814 => dict.encode_subblock_a814(data, n, &huffman),
                    BlockMode::Compat => dict.encode_subblock(data, n, &huffman, Mode::Compat),
                    BlockMode::Compact => dict.encode_subblock(data, n, &huffman, Mode::Compact),
                }?;
                let end = cursor + block.len();
                if end > limit || image[cursor..end].iter().any(|&b| b != 0xff) {
                    return Err(format!("no free space for sub-block {n}"));
                }
                image[cursor..end].copy_from_slice(&block);
                *len = block.len() as u16;
                cursor = end;
            }
            let index = MAIN_INDEX + page * 8;
            image[index..index + 8].copy_from_slice(&entry.to_bytes());
        }
        image[field..field + 4].copy_from_slice(&(cursor as u32).to_be_bytes());
    }
    image.copy_within(MAIN_INDEX + MAIN_ENTRIES * 8..HUFFMAN, WS_INDEX);
    if decompress_firmware(&image)? != raw {
        return Err("recompressed payload failed verification".into());
    }
    Ok(image)
}

/// Require exact equality across the entire flash, including padding.
pub fn verify(image: &[u8]) -> Result<(), String> {
    let raw = decompress_firmware(image)?;
    let rebuilt = recompress_firmware(image, &raw)?;
    if let Some(i) = image.iter().zip(rebuilt).position(|(&a, b)| a != b) {
        return Err(format!("first round-trip mismatch at {i:#08x}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic container with a complete codebook and placeholder stream lengths.
    // Symbols 0..225 have eight bits. The remaining 60 have nine.
    fn template() -> Vec<u8> {
        let mut image = vec![0xff; ROM_SIZE];
        image[0x3800..0x3806].copy_from_slice(b"MT1887");
        image[0xf9084..0xf9088].copy_from_slice(b"A814");
        image[0xb02c..0xb030].copy_from_slice(b"CDD\x09");
        image.copy_within(0xb02c..MAIN_INDEX, WS_START);
        let table = (0..128u16)
            .map(|i| 0x19e + 2 * i)
            .chain(0..226)
            .chain((0..30).map(|i| 0x400 + 0x19e + 256 + 2 * i))
            .chain(226..286);
        for (slot, value) in image[HUFFMAN..FIRST_DATA].chunks_mut(2).zip(table) {
            slot.copy_from_slice(&value.to_le_bytes());
        }
        let mut cursor = FIRST_DATA;
        for i in 0..TOTAL_ENTRIES {
            if i == MAIN_ENTRIES {
                image[MAIN_END_FIELD..MAIN_END_FIELD + 4]
                    .copy_from_slice(&(cursor as u32).to_be_bytes());
                cursor = FIRST_WS_DATA;
            }
            let at = MAIN_INDEX + i * 8;
            image[at..at + 8].copy_from_slice(
                &IndexEntry {
                    addr: cursor as u32,
                    lens: [1; 4],
                }
                .to_bytes(),
            );
            cursor += 4;
        }
        image[WS_END_FIELD..WS_END_FIELD + 4].copy_from_slice(&(cursor as u32).to_be_bytes());
        image.copy_within(MAIN_INDEX + MAIN_ENTRIES * 8..HUFFMAN, WS_INDEX);
        image[WS_LIMIT] = 0x68;
        image
    }

    #[test]
    fn regenerate_both_streams() {
        let mut raw = vec![0; RAW_SIZE];
        for i in [DICT_SIZE - 1, DICT_SIZE, MAIN_ENTRIES * 4096, RAW_SIZE - 1] {
            raw[i] = 0x73;
        }
        let image = recompress_firmware(&template(), &raw).unwrap();
        assert_eq!(decompress_firmware(&image).unwrap(), raw);
        assert_eq!(image[WS_LIMIT], 0x68);
        let mut erased = image.clone();
        for (start, field) in [(FIRST_DATA, MAIN_END_FIELD), (FIRST_WS_DATA, WS_END_FIELD)] {
            erased[start..read_end(&image, field)].fill(0);
        }
        assert!(recompress_firmware(&erased, &raw).unwrap() == image);
        assert!(decompress_firmware(&erased).is_err());
    }

    #[test]
    fn policy_selects_encoder_across_partitions() {
        let original = template();
        let mut raw = vec![0; RAW_SIZE];
        let first_ws = MAIN_ENTRIES * 4;
        let sample = b"abcXbcdefYabcdef";
        for n in [0, first_ws, first_ws + 1] {
            let start = n * SUBBLOCK_RAW_SIZE;
            raw[start..start + sample.len()].copy_from_slice(sample);
        }
        let mut calls = 0;
        let image = recompress_with_policy(&original, &raw, |n| {
            assert_eq!(n, calls);
            calls += 1;
            if n == 0 {
                BlockMode::Compat
            } else if n == first_ws {
                BlockMode::Compact
            } else {
                BlockMode::A814
            }
        })
        .unwrap();
        let ranges = subblock_ranges(&image).unwrap();
        assert_eq!(calls, TOTAL_ENTRIES * 4);
        assert_eq!(ranges.len(), calls);
        assert_eq!(ranges[first_ws].start, FIRST_WS_DATA);
        let h = HuffmanCodec::from_table_bytes(&original[HUFFMAN..FIRST_DATA]).unwrap();
        for (n, mode) in [(0, Mode::Compat), (first_ws, Mode::Compact)] {
            let dict = PresetDictIndex::new(if n == 0 { &[] } else { &raw[..DICT_SIZE] });
            let offset = n * SUBBLOCK_RAW_SIZE;
            let expected = dict
                .encode_subblock(&raw[offset..offset + SUBBLOCK_RAW_SIZE], n, &h, mode)
                .unwrap();
            assert_eq!(image[ranges[n].clone()], expected);
        }
        assert_eq!(decompress_firmware(&image).unwrap(), raw);
    }

    #[test]
    fn reject_invalid_layout() {
        let original = template();
        assert!(read_entries(&original).is_ok());
        assert!(read_entries(&original[..ROM_SIZE - 1]).is_err());
        for at in [
            0x3800,
            0xf9084,
            WS_START,
            WS_INDEX,
            MAIN_END_FIELD,
            WS_END_FIELD,
            MAIN_INDEX + 7,
        ] {
            let mut image = original.clone();
            image[at] ^= 1;
            assert!(read_entries(&image).is_err());
        }
        assert!(recompress_firmware(&original, &[]).is_err());
    }
}
