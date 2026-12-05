//! MediaTek MT1809 CDD\x09 Firmware Decompressor & Recompressor Library.

pub mod crc8;
pub mod huffman;
pub mod lz77;

use crate::huffman::HuffmanCodec;
use crate::lz77::{decode_subblock, CompressionMode, PresetDictIndex, SUBBLOCK_RAW_SIZE};

pub use crate::lz77::CompressionMode as Mode;

#[derive(Clone, Copy, Debug)]
pub struct RecompressOptions {
    pub mode: CompressionMode,
    /// If true, unchanged 1 KB sub-blocks are copied verbatim from `template_1mb`
    /// (for sub-blocks >= 48, only when the 32 KB preset dictionary is also unchanged).
    pub keep_unchanged: bool,
}

impl Default for RecompressOptions {
    fn default() -> Self {
        Self {
            mode: CompressionMode::Compat,
            keep_unchanged: false,
        }
    }
}

#[derive(Debug)]
pub struct RecompressStats {
    pub passthrough_subblocks: usize,
    pub recompressed_subblocks: usize,
    pub zero_len_subblocks: usize,
}

pub const FLASH_SIZE: usize = 1024 * 1024; // 1 MB
pub const PARTITION_HDR_OFF: usize = 0x007000;
pub const MAIN_CDD_OFF: usize = 0x00702C;
pub const MAIN_INDEX_OFF: usize = 0x00704C;
pub const MAIN_HUFF_OFF: usize = 0x007F4C;
pub const MAIN_CHECKSUM_OFF: usize = 0x0CFFFA;
pub const MAIN_REGION_END: usize = 0x0D0000;

pub const WS_CDD_OFF: usize = 0x0D0000;
pub const WS_INDEX_OFF: usize = 0x0D0020;
pub const WS_DATA_START: usize = 0x0D02A0;
pub const WS_TAIL_OFF: usize = 0x0EEFE0;
pub const WS_CHECKSUM_OFF: usize = 0x0EEFFA;
pub const WS_REGION_END: usize = 0x0EF000;

pub const MAIN_ENTRIES: usize = 400; // 1600 x 1 KB
pub const WS_ENTRIES: usize = 80; // 320 x 1 KB
pub const TOTAL_ENTRIES: usize = MAIN_ENTRIES + WS_ENTRIES; // 480
pub const TOTAL_SUBBLOCKS: usize = TOTAL_ENTRIES * 4; // 1920
pub const DECOMPRESSED_SIZE: usize = TOTAL_SUBBLOCKS * SUBBLOCK_RAW_SIZE; // 1,966,080 bytes

pub const PRESET_DICT_START_SUBBLOCK: usize = 16; // 0x004000
pub const PRESET_DICT_END_SUBBLOCK: usize = 48; // 0x00C000
pub const UNMAPPED_MAIN_START: usize = 1552; // 0x184000..0x18FFFF (48 KB zero-len in original)

pub const TARGET_BOOT_MAIN_SUM: u16 = 0x7893;
pub const TARGET_WS_SUM: u16 = 0x9F88;
pub const TARGET_FULL_SUM: u16 = 0xA01B;

/// 16-bit Big-Endian modular sum (`mod 0x10000`).
pub fn sum16_be(data: &[u8]) -> u16 {
    let mut acc: u32 = 0;
    for chunk in data.chunks_exact(2) {
        acc = (acc + u16::from_be_bytes([chunk[0], chunk[1]]) as u32) & 0xFFFF;
    }
    acc as u16
}

/// Adjusts a 2-byte Big-Endian checksum slot inside `region` so that `sum16_be(region) == target`.
pub fn balance_checksum16_be(region: &mut [u8], slot_offset: usize, target: u16) {
    assert!(slot_offset % 2 == 0 && slot_offset + 2 <= region.len());
    region[slot_offset] = 0;
    region[slot_offset + 1] = 0;
    let cur = sum16_be(region);
    let patch = target.wrapping_sub(cur);
    let bytes = patch.to_be_bytes();
    region[slot_offset] = bytes[0];
    region[slot_offset + 1] = bytes[1];
    debug_assert_eq!(sum16_be(region), target);
}

#[derive(Clone, Copy, Debug)]
pub struct IndexEntry {
    pub lens: [u16; 4],
    pub addr: u32,
}

impl IndexEntry {
    pub fn from_bytes(b: &[u8]) -> Self {
        let val = u64::from_le_bytes(b[..8].try_into().unwrap());
        Self {
            lens: [
                ((val >> 0) & 0x7FF) as u16,
                ((val >> 11) & 0x7FF) as u16,
                ((val >> 22) & 0x7FF) as u16,
                ((val >> 33) & 0x7FF) as u16,
            ],
            addr: ((val >> 44) & 0xFFFFF) as u32,
        }
    }

    pub fn to_bytes(self) -> [u8; 8] {
        let val: u64 = ((self.lens[0] as u64) & 0x7FF)
            | (((self.lens[1] as u64) & 0x7FF) << 11)
            | (((self.lens[2] as u64) & 0x7FF) << 22)
            | (((self.lens[3] as u64) & 0x7FF) << 33)
            | (((self.addr as u64) & 0xFFFFF) << 44);
        val.to_le_bytes()
    }
}

/// Reads the dynamic start offset of the Main compressed stream from Page 0's index entry.
/// The static Huffman table occupies `MAIN_HUFF_OFF..main_data_start(fw)`.
pub fn main_data_start(fw: &[u8]) -> Result<usize, String> {
    if fw.len() < MAIN_INDEX_OFF + 8 {
        return Err("Firmware image too small to contain Page 0 index entry".to_string());
    }
    let e0 = IndexEntry::from_bytes(&fw[MAIN_INDEX_OFF..MAIN_INDEX_OFF + 8]);
    let start = e0.addr as usize;
    if start < MAIN_HUFF_OFF + 256 || start >= MAIN_CHECKSUM_OFF || (start - MAIN_HUFF_OFF) % 2 != 0
    {
        return Err(format!(
            "Invalid Page 0 Main data start address: 0x{start:06X}"
        ));
    }
    Ok(start)
}

#[derive(Debug)]
pub struct FirmwareInfo {
    pub main_data_start: usize,
    pub huff_table_entries: usize,
    pub main_end_hdr: u32,
    pub ws_end_hdr: u32,
    pub boot_main_sum: u16,
    pub ws_sum: u16,
    pub full_sum: u16,
    pub ws_mirror_matches: bool,
    pub main_non_zero_subblocks: usize,
    pub ws_non_zero_subblocks: usize,
    pub main_compressed_bytes: usize,
    pub ws_compressed_bytes: usize,
}

pub fn inspect_firmware(fw: &[u8]) -> Result<FirmwareInfo, String> {
    if fw.len() != FLASH_SIZE {
        return Err(format!(
            "Expected {FLASH_SIZE}-byte 1 MB firmware image, got {} bytes",
            fw.len()
        ));
    }
    if &fw[MAIN_CDD_OFF..MAIN_CDD_OFF + 4] != b"CDD\x09" {
        return Err("Missing CDD\\x09 magic at 0x00702C".to_string());
    }
    if &fw[WS_CDD_OFF..WS_CDD_OFF + 4] != b"CDD\x09" {
        return Err("Missing CDD\\x09 magic at 0x0D0000".to_string());
    }

    let data_start = main_data_start(fw)?;
    let main_end_hdr = u32::from_be_bytes(fw[PARTITION_HDR_OFF + 0x20..PARTITION_HDR_OFF + 0x24].try_into().unwrap());
    let ws_end_hdr = u32::from_be_bytes(fw[PARTITION_HDR_OFF + 0x24..PARTITION_HDR_OFF + 0x28].try_into().unwrap());

    let ws_mirror_matches =
        fw[MAIN_INDEX_OFF + MAIN_ENTRIES * 8..MAIN_INDEX_OFF + TOTAL_ENTRIES * 8]
            == fw[WS_INDEX_OFF..WS_INDEX_OFF + WS_ENTRIES * 8];

    let mut main_non_zero = 0usize;
    let mut main_bytes = 0usize;
    for i in 0..MAIN_ENTRIES {
        let e = IndexEntry::from_bytes(&fw[MAIN_INDEX_OFF + i * 8..MAIN_INDEX_OFF + (i + 1) * 8]);
        for l in e.lens {
            if l > 0 {
                main_non_zero += 1;
                main_bytes += l as usize;
            }
        }
    }

    let mut ws_non_zero = 0usize;
    let mut ws_bytes = 0usize;
    for i in 0..WS_ENTRIES {
        let e = IndexEntry::from_bytes(&fw[WS_INDEX_OFF + i * 8..WS_INDEX_OFF + (i + 1) * 8]);
        for l in e.lens {
            if l > 0 {
                ws_non_zero += 1;
                ws_bytes += l as usize;
            }
        }
    }

    Ok(FirmwareInfo {
        main_data_start: data_start,
        huff_table_entries: (data_start - MAIN_HUFF_OFF) / 2,
        main_end_hdr,
        ws_end_hdr,
        boot_main_sum: sum16_be(&fw[0..MAIN_REGION_END]),
        ws_sum: sum16_be(&fw[WS_CDD_OFF..WS_REGION_END]),
        full_sum: sum16_be(fw),
        ws_mirror_matches,
        main_non_zero_subblocks: main_non_zero,
        ws_non_zero_subblocks: ws_non_zero,
        main_compressed_bytes: main_bytes,
        ws_compressed_bytes: ws_bytes,
    })
}

/// Decompresses a 1 MB MT1809 CDD\x09 firmware image into its 1,966,080-byte
/// (1600 KB Main + 320 KB WS) plaintext image, verifying every sub-block CRC-8.
pub fn decompress_firmware(fw: &[u8]) -> Result<Vec<u8>, String> {
    if fw.len() != FLASH_SIZE {
        return Err(format!("Expected {FLASH_SIZE}-byte image, got {}", fw.len()));
    }
    if &fw[MAIN_CDD_OFF..MAIN_CDD_OFF + 4] != b"CDD\x09" {
        return Err("Missing CDD\\x09 magic at 0x00702C".to_string());
    }

    let data_start = main_data_start(fw)?;
    let huff = HuffmanCodec::from_table_bytes(&fw[MAIN_HUFF_OFF..data_start])?;

    // Pass 1: decode first 48 KB (entries 0..12) to build the 32 KB preset dictionary Main[0x4000..0xC000]
    let mut first48 = Vec::with_capacity(PRESET_DICT_END_SUBBLOCK * SUBBLOCK_RAW_SIZE);
    for i in 0..(PRESET_DICT_END_SUBBLOCK / 4) {
        let e = IndexEntry::from_bytes(&fw[MAIN_INDEX_OFF + i * 8..MAIN_INDEX_OFF + (i + 1) * 8]);
        let mut cur = e.addr as usize;
        for (k, &l) in e.lens.iter().enumerate() {
            let l = l as usize;
            let sidx = i * 4 + k;
            let page = decode_subblock(&fw[cur..cur + l], sidx, &huff, &[], true)?;
            first48.extend_from_slice(&page);
            cur += l;
        }
    }
    let preset = &first48[PRESET_DICT_START_SUBBLOCK * SUBBLOCK_RAW_SIZE
        ..PRESET_DICT_END_SUBBLOCK * SUBBLOCK_RAW_SIZE];

    // Pass 2: decode all 480 entries (1920 sub-blocks)
    let mut out = Vec::with_capacity(DECOMPRESSED_SIZE);
    out.extend_from_slice(&first48);

    for i in (PRESET_DICT_END_SUBBLOCK / 4)..TOTAL_ENTRIES {
        let e = IndexEntry::from_bytes(&fw[MAIN_INDEX_OFF + i * 8..MAIN_INDEX_OFF + (i + 1) * 8]);
        let mut cur = e.addr as usize;
        for (k, &l) in e.lens.iter().enumerate() {
            let l = l as usize;
            let sidx = i * 4 + k;
            let page = decode_subblock(&fw[cur..cur + l], sidx, &huff, preset, true)?;
            out.extend_from_slice(&page);
            cur += l;
        }
    }

    Ok(out)
}

/// Re-compresses a 1,966,080-byte plaintext firmware image back into a valid 1 MB
/// MT1809 CDD\x09 Flash image using `template_1mb` for the bootloader, headers,
/// static Huffman table, and WS tail metadata.
pub fn recompress_firmware(
    template_1mb: &[u8],
    raw_img: &[u8],
    opts: RecompressOptions,
) -> Result<(Vec<u8>, RecompressStats), String> {
    if template_1mb.len() != FLASH_SIZE {
        return Err(format!(
            "Template must be {FLASH_SIZE} bytes, got {}",
            template_1mb.len()
        ));
    }
    if raw_img.len() != DECOMPRESSED_SIZE {
        return Err(format!(
            "Raw image must be {DECOMPRESSED_SIZE} bytes, got {}",
            raw_img.len()
        ));
    }
    if &template_1mb[MAIN_CDD_OFF..MAIN_CDD_OFF + 4] != b"CDD\x09" {
        return Err("Template is not a valid MT1809 CDD\\x09 image".to_string());
    }

    let data_start = main_data_start(template_1mb)?;
    let huff = HuffmanCodec::from_table_bytes(&template_1mb[MAIN_HUFF_OFF..data_start])?;

    let orig_raw = if opts.keep_unchanged {
        Some(decompress_firmware(template_1mb)?)
    } else {
        None
    };

    let preset_range = (PRESET_DICT_START_SUBBLOCK * SUBBLOCK_RAW_SIZE)
        ..(PRESET_DICT_END_SUBBLOCK * SUBBLOCK_RAW_SIZE);
    let preset_slice = &raw_img[preset_range.clone()];
    let preset_unchanged = orig_raw
        .as_ref()
        .map(|orig| &orig[preset_range.clone()] == preset_slice)
        .unwrap_or(false);

    // Pre-extract original sub-block slices if keep_unchanged is enabled
    let mut orig_slices: Vec<(usize, usize)> = Vec::new();
    if opts.keep_unchanged {
        orig_slices.reserve(TOTAL_SUBBLOCKS);
        for i in 0..TOTAL_ENTRIES {
            let e = IndexEntry::from_bytes(
                &template_1mb[MAIN_INDEX_OFF + i * 8..MAIN_INDEX_OFF + (i + 1) * 8],
            );
            let mut cur = e.addr as usize;
            for &l in &e.lens {
                let l = l as usize;
                orig_slices.push((cur, l));
                cur += l;
            }
        }
    }

    let empty_dict = PresetDictIndex::new(&[]);
    let preset_dict = PresetDictIndex::new(preset_slice);

    let mut out = template_1mb.to_vec();
    out[data_start..MAIN_CHECKSUM_OFF].fill(0xFF);
    out[WS_DATA_START..WS_TAIL_OFF].fill(0xFF);

    let mut all_entries = Vec::with_capacity(TOTAL_ENTRIES);
    let mut stats = RecompressStats {
        passthrough_subblocks: 0,
        recompressed_subblocks: 0,
        zero_len_subblocks: 0,
    };

    let try_passthrough = |sidx: usize, page: &[u8]| -> Option<&[u8]> {
        let orig = orig_raw.as_ref()?;
        if sidx >= PRESET_DICT_END_SUBBLOCK && !preset_unchanged {
            return None;
        }
        let orig_page = &orig[sidx * SUBBLOCK_RAW_SIZE..(sidx + 1) * SUBBLOCK_RAW_SIZE];
        if orig_page == page {
            let (off, len) = orig_slices[sidx];
            Some(&template_1mb[off..off + len])
        } else {
            None
        }
    };

    // 1. Compress Main region (entries 0..400 -> sub-blocks 0..1600)
    let mut main_cursor = data_start;
    for i in 0..MAIN_ENTRIES {
        let entry_addr = main_cursor as u32;
        let mut lens = [0u16; 4];
        for k in 0..4 {
            let sidx = i * 4 + k;
            let page = &raw_img[sidx * SUBBLOCK_RAW_SIZE..(sidx + 1) * SUBBLOCK_RAW_SIZE];

            if let Some(orig_blk) = try_passthrough(sidx, page) {
                if orig_blk.is_empty() {
                    lens[k] = 0;
                    stats.zero_len_subblocks += 1;
                } else {
                    if main_cursor + orig_blk.len() > MAIN_CHECKSUM_OFF {
                        return Err(format!(
                            "Main stream overflowed 0x{MAIN_CHECKSUM_OFF:06X} at sub-block {sidx}"
                        ));
                    }
                    out[main_cursor..main_cursor + orig_blk.len()].copy_from_slice(orig_blk);
                    main_cursor += orig_blk.len();
                    lens[k] = orig_blk.len() as u16;
                    stats.passthrough_subblocks += 1;
                }
                continue;
            }

            if sidx >= UNMAPPED_MAIN_START && page.iter().all(|&b| b == 0xFF) {
                lens[k] = 0;
                stats.zero_len_subblocks += 1;
                continue;
            }

            let dict = if sidx < PRESET_DICT_END_SUBBLOCK {
                &empty_dict
            } else {
                &preset_dict
            };
            let comp = dict.encode_subblock(page, sidx, &huff, opts.mode)?;
            if main_cursor + comp.len() > MAIN_CHECKSUM_OFF {
                return Err(format!(
                    "Main compressed stream overflowed 0x{MAIN_CHECKSUM_OFF:06X} at sub-block {sidx}"
                ));
            }
            out[main_cursor..main_cursor + comp.len()].copy_from_slice(&comp);
            main_cursor += comp.len();
            lens[k] = comp.len() as u16;
            stats.recompressed_subblocks += 1;
        }
        all_entries.push(IndexEntry {
            lens,
            addr: entry_addr,
        });
    }
    let main_end = main_cursor as u32;

    // 2. Compress WS region (entries 400..480 -> sub-blocks 1600..1920)
    let mut ws_cursor = WS_DATA_START;
    for i in 0..WS_ENTRIES {
        let entry_addr = ws_cursor as u32;
        let mut lens = [0u16; 4];
        for k in 0..4 {
            let sidx = (MAIN_ENTRIES + i) * 4 + k;
            let page = &raw_img[sidx * SUBBLOCK_RAW_SIZE..(sidx + 1) * SUBBLOCK_RAW_SIZE];

            if let Some(orig_blk) = try_passthrough(sidx, page) {
                if ws_cursor + orig_blk.len() > WS_TAIL_OFF {
                    return Err(format!(
                        "WS stream overflowed 0x{WS_TAIL_OFF:06X} at sub-block {sidx}"
                    ));
                }
                out[ws_cursor..ws_cursor + orig_blk.len()].copy_from_slice(orig_blk);
                ws_cursor += orig_blk.len();
                lens[k] = orig_blk.len() as u16;
                stats.passthrough_subblocks += 1;
                continue;
            }

            let comp = preset_dict.encode_subblock(page, sidx, &huff, opts.mode)?;
            if ws_cursor + comp.len() > WS_TAIL_OFF {
                return Err(format!(
                    "WS compressed stream overflowed 0x{WS_TAIL_OFF:06X} at sub-block {sidx}"
                ));
            }
            out[ws_cursor..ws_cursor + comp.len()].copy_from_slice(&comp);
            ws_cursor += comp.len();
            lens[k] = comp.len() as u16;
            stats.recompressed_subblocks += 1;
        }
        all_entries.push(IndexEntry {
            lens,
            addr: entry_addr,
        });
    }
    let ws_end = ws_cursor as u32;

    // 3. Write partition header end addresses
    out[PARTITION_HDR_OFF + 0x20..PARTITION_HDR_OFF + 0x24]
        .copy_from_slice(&main_end.to_be_bytes());
    out[PARTITION_HDR_OFF + 0x24..PARTITION_HDR_OFF + 0x28]
        .copy_from_slice(&ws_end.to_be_bytes());

    // 4. Write Main 480-entry index table & WS 80-entry mirror
    for (i, entry) in all_entries.iter().enumerate() {
        let bytes = entry.to_bytes();
        out[MAIN_INDEX_OFF + i * 8..MAIN_INDEX_OFF + (i + 1) * 8].copy_from_slice(&bytes);
        if i >= MAIN_ENTRIES {
            let wi = i - MAIN_ENTRIES;
            out[WS_INDEX_OFF + wi * 8..WS_INDEX_OFF + (wi + 1) * 8].copy_from_slice(&bytes);
        }
    }

    // 5. Balance region checksums
    balance_checksum16_be(
        &mut out[0..MAIN_REGION_END],
        MAIN_CHECKSUM_OFF,
        TARGET_BOOT_MAIN_SUM,
    );
    balance_checksum16_be(
        &mut out[WS_CDD_OFF..WS_REGION_END],
        WS_CHECKSUM_OFF - WS_CDD_OFF,
        TARGET_WS_SUM,
    );

    if sum16_be(&out) != TARGET_FULL_SUM {
        return Err(format!(
            "Full 1 MB checksum mismatch after balancing: got 0x{:04X}, expected 0x{:04X}",
            sum16_be(&out),
            TARGET_FULL_SUM
        ));
    }

    Ok((out, stats))
}
