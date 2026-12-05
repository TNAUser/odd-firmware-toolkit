//! CRC-8 (polynomial 0x31, initial value 0x00) used as the 1-byte per-subblock
//! integrity tag in MediaTek MT1809 CDD\x09 firmware images.

const fn build_table() -> [u8; 256] {
    let mut tbl = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u8;
        let mut b = 0;
        while b < 8 {
            if (c & 0x80) != 0 {
                c = (c << 1) ^ 0x31;
            } else {
                c <<= 1;
            }
            b += 1;
        }
        tbl[i] = c;
        i += 1;
    }
    tbl
}

const CRC8_TABLE: [u8; 256] = build_table();

/// Computes CRC-8 (poly 0x31, init 0x00) over `data`.
pub fn crc8_31(data: &[u8]) -> u8 {
    let mut c = 0u8;
    for &b in data {
        c = CRC8_TABLE[(c ^ b) as usize];
    }
    c
}

/// Computes the MT1809 sub-block CRC-8 tag:
/// `CRC8( (sub_idx * 1024) as 24-bit big-endian || raw_1024_bytes )`.
pub fn subblock_crc8(sub_idx: usize, raw_page: &[u8]) -> u8 {
    let vaddr = (sub_idx as u32) * 1024;
    let hdr = [
        ((vaddr >> 16) & 0xFF) as u8,
        ((vaddr >> 8) & 0xFF) as u8,
        (vaddr & 0xFF) as u8,
    ];
    let mut c = 0u8;
    for &b in &hdr {
        c = CRC8_TABLE[(c ^ b) as usize];
    }
    for &b in raw_page {
        c = CRC8_TABLE[(c ^ b) as usize];
    }
    c
}
