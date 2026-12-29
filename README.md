# odd-firmware-toolkit

English | [简体中文](README.zh-CN.md)

**Open-source Rust toolkit for optical disc drive (ODD) firmware reverse engineering, decompression, verification, and bit-exact recompression.**

> The workspace supports MT1809 and the ASUS A814 layout on MT1887.

---

## Workspace Crates

| Crate | Target | Status |
| :--- | :--- | :--- |
| [`mt1809-cdd`](crates/mt1809-cdd) | MediaTek `MT1809` (`CDD\x09`) 1 MB Flash decompressor, recompressor & verifier | Verified bit-exact (SHA-256 identical) |
| [`mt1887-cdd`](crates/mt1887-cdd) | ASUS SDRW-08D2S-U MT1887 A814, 1 MiB | Verified bit-exact on one stock dump. See the [A814 instructions](crates/mt1887-cdd/README.md) |

---

## 1. Applicability (`mt1809-cdd`)

### Verified Targets
- **Chipset**: MediaTek `MT1809` (8051 core + hardware `CDD\x09` on-the-fly page decompressor, 1 MB SPI Flash, `SIGN_180x`)
- **Verified Firmware Images**:
  - Pioneer `DVR-220L` Rev `1.01` (`2012-06-05`, QSI OEM `DDW-243S`, 1 MB raw Flash)
  - Pioneer `DVR-220L` Rev `1.01` (`2012-10-25`, QSI OEM `DDW-243K`, 1 MB raw Flash)

### Not Applicable
- **Uncompressed older MediaTek chipsets**: e.g. `MT1839` (Pioneer `DVR-219L` / QSI `DDW-242S`) and `MT1859`/`MT1868`/`MT1869` (Pioneer `DVR-218L` / QSI `DDW-241S`), which use 2 MB uncompressed Flash images without `CDD\x09`.
- **Non-1 MB or differently partitioned `CDD` variants**: This crate targets the standard 1 MB `MT1809` layout (`0x00702C` Main `CDD\x09`, `0x0D0000` Write Strategy `CDD\x09`, 480 index entries).
- **Template preservation**: Recompression preserves the template's 28 KB Bootloader (`0x000000..0x006FFF`), 1,004-byte static Huffman table (`0x007F4C..0x008337`), and region trailers (`09HZ` / `H5WS`).

---

## 2. Features

- **Zero External Dependencies**: Pure Rust `std`, fast release build (~2–3 s), portable single binary.
- **Full `CDD\x09` Decompression**: Expands 1 MB Flash (`1,048,576` B) → 1.92 MB plaintext (`1,966,080` B = `1,600 KB` Main + `320 KB` Write Strategy) with **100% per-subblock CRC-8 verification**.
- **Three Recompression Modes**:
  - `--compat` *(default)*: Pure greedy longest-match LZ77 (nearest distance on tie) — reproduces MediaTek's official compressor **bit-for-bit (identical SHA-256 across all 1,048,576 bytes)**.
  - `--keep-unchanged` *(alias `--patch`)*: Copies unmodified 1 KB sub-blocks verbatim from the template image and only recompresses modified pages. Automatically disables passthrough for sub-blocks `>= 48` if the 32 KB preset dictionary (`Main[0x4000..0xBFFF]`) itself is modified.
  - `--compact`: Huffman-bit-cost-aware lazy LZ77 (~19 KB smaller than official output, using the exact same token subset).
- **Automatic Metadata & Checksum Rebuild**:
  - Rebuilds the 480-entry Main index table (`0x00704C..0x007F4B`) and 80-entry WS mirror (`0x0D0020..0x0D029F`).
  - Updates partition header end addresses (`0x007020..0x007027`).
  - Recomputes all 1,872 per-subblock `CRC-8` integrity tags.
  - Balances both 16-bit Big-Endian region checksum slots (`0x0CFFFA` and `0x0EEFFA`).
- **Built-in Round-Trip Self-Check**: Every `recompress` invocation decompresses the newly generated 1 MB image in memory and asserts byte-for-byte equality with the input plaintext before writing to disk.

---

## 3. `MT1809 CDD\x09` Technical Specification

### 3.1 1 MB SPI Flash Layout

| Flash Range | Size | Description |
| :--- | :--- | :--- |
| `0x000000 .. 0x006FFF` | 28 KB | Plaintext 8051 Bootloader (`SIGN_180x`) |
| `0x007000 .. 0x00702B` | 44 B | Partition header (`+0x20`: Main end, `+0x24`: WS end) |
| `0x00702C .. 0x00704B` | 32 B | Main `CDD\x09` header |
| `0x00704C .. 0x007F4B` | 3,840 B | 480 × 8-byte Page Index Table (`0..399` Main + `400..479` WS mirror) |
| `0x007F4C .. 0x008337` | 1,004 B | Static two-level Huffman table (`502 × uint16_le`) |
| `0x008338 .. 0x0CFFF9` | ~818 KB | Main compressed sub-blocks (`0..1551`; `1552..1599` are zero-length unmapped `0xFF`) |
| `0x0CFFFA .. 0x0CFFFF` | 6 B | 2-byte BE checksum slot (`0x0CFFFA`) + `"09HZ"` tag |
| `0x0D0000 .. 0x0D001F` | 32 B | WS `CDD\x09` header (mirror of `0x00702C`) |
| `0x0D0020 .. 0x0D029F` | 640 B | 80 × 8-byte WS Page Index Table (identical to Main entries `400..479`) |
| `0x0D02A0 .. 0x0EEFDF` | ~126 KB | WS compressed sub-blocks (`1600..1919`, 320 KB raw) |
| `0x0EEFE0 .. 0x0EEFFF` | 32 B | WS metadata + 2-byte BE checksum slot (`0x0EEFFA`) + `"H5WS"` tag |
| `0x0EF000 .. 0x0FFFFF` | 68 KB | NVRAM / reserved area (`0xFF` / `0x00` in update images) |

### 3.2 Compression Format

1. **Page Index Entry (64-bit little-endian)**:
   - `bits[0..10]`, `bits[11..21]`, `bits[22..32]`, `bits[33..43]`: four 11-bit compressed lengths (`0..2047`) for four consecutive 1 KB sub-blocks.
   - `bits[44..63]`: 20-bit Flash start address of sub-block 0.
2. **Static Two-Level Huffman Table (`502 × uint16_le`)**:
   - Entries `0..127`: 7-bit Level-1 lookup table (`(v >> 10)` = code length `3..7`; `v & 0x3FF` = symbol or Level-2 node pointer `>= 0x19E`).
   - Entries `128..501`: Level-2 tree nodes (`(v >> 10) == 0` leaf, `1` 1-bit branch, `2` 2-bit branch; base offset `0x19E`).
   - Exactly **286 symbols**: `0x000..0x0FF` literals, `0x100` End-of-Block, `0x101..0x11D` standard RFC 1951 DEFLATE match lengths (`3..258`, MSB-first extra bits).
3. **Extended LZ77 Distance & 32 KB Preset Dictionary**:
   - Fixed 5-bit distance code (`0..31`) + MSB-first extra bits: standard RFC 1951 (`0..29`, distances `1..32768`) extended with `30` (`base=32769`, 14 extra bits) and `31` (`base=49153`, 14 extra bits).
   - Sub-blocks `0..47` (`0x0000..0xBFFF`) decode with an empty initial window; sub-blocks `>= 48` (including all WS sub-blocks `1600..1919`) decode against the fixed 32 KB preset dictionary `Main[0x4000..0xBFFF]` (matching Bootloader MMIO `0x822C = 0x00004000`).
4. **Per-Subblock Integrity Tag (`blk[0]`)**:
   - `CRC-8` (polynomial `0x31`, initial value `0x00`) computed over `(sub_idx * 1024).to_be_bytes()[1..4] || raw_1024_bytes`.

### 3.3 Checksum Mechanism

Verified both across multiple firmware revisions and by disassembling the official `PIONEER-DVR-220L 1.01.EXE` flasher (`0x00404857..0x004048FA`):

- **Boot + Main**: `sum16_be(0x000000 .. 0x0CFFFC) == 0x0000` (balanced by `0x0CFFFA..0x0CFFFB`). Including `"09HZ"` (`0x3039 + 0x485A = 0x7893`), `sum16_be(0x000000 .. 0x0D0000) == 0x7893`.
- **Write Strategy**: `sum16_be(0x0D0000 .. 0x0EEFFC) == 0x0000` (balanced by `0x0EEFFA..0x0EEFFB`). Including `"H5WS"` (`0x4835 + 0x5753 = 0x9F88`), `sum16_be(0x0D0000 .. 0x0EF000) == 0x9F88`.
- **Full 1 MB**: With the fixed NVRAM/padding region sum (`0x8800`), `sum16_be(0x000000 .. 0x100000) == 0xA01B`.

---

## 4. Usage

### Build
```powershell
cargo build --release
```

### CLI Commands
```powershell
# Inspect headers, compressed sizes, index mirror, and all 3 checksums
.\target\release\mt1809-cdd.exe inspect firmware_1mb.bin

# Verify all 1,872 sub-block CRC-8s and region checksums
.\target\release\mt1809-cdd.exe verify firmware_1mb.bin

# Decompress 1 MB Flash image -> 1,966,080-byte raw plaintext
.\target\release\mt1809-cdd.exe decompress firmware_1mb.bin raw.bin

# Recompress with maximum compatibility (default, SHA-256 identical to official)
.\target\release\mt1809-cdd.exe recompress template_1mb.bin raw.bin rebuilt_1mb.bin --compat

# Incremental passthrough (copy untouched 1 KB pages verbatim, recompress only edited pages)
.\target\release\mt1809-cdd.exe recompress template_1mb.bin raw_mod.bin patched_1mb.bin --compat --keep-unchanged

# Compact mode (~19 KB smaller)
.\target\release\mt1809-cdd.exe recompress template_1mb.bin raw_mod.bin compact_1mb.bin --compact
```

### Rust Library API
```rust
use mt1809_cdd::{decompress_firmware, recompress_firmware, Mode, RecompressOptions};

let fw_1mb = std::fs::read("fw_120605_DDW243S_1MB.bin")?;
let mut raw = decompress_firmware(&fw_1mb)?;
// ... modify `raw` (1,966,080 bytes) ...
let (rebuilt_1mb, stats) = recompress_firmware(
    &fw_1mb,
    &raw,
    RecompressOptions {
        mode: Mode::Compat,
        keep_unchanged: true,
    },
)?;
```

---

## 5. Verification Benchmarks

Tested on both Pioneer `DVR-220L` 1.01 firmware images (`--compat` full recompression with `passthrough = 0`):

| Firmware Image | Main / WS Compressed | Decompress | Recompress + Self-Check | SHA-256 vs Official Factory Binary |
| :--- | :--- | :--- | :--- | :--- |
| `fw_120605_DDW243S_1MB.bin` | `749,867 B` / `63,030 B` | `17.9 ms` | `159.2 ms` (`36.7 ms` passthrough) | `55B00888...AC8876` (**100% Match**) |
| `fw_121025_DDW243K_1MB.bin` | `754,392 B` / `63,338 B` | `18.1 ms` | `156.2 ms` | `D8BF6103...C29431` (**100% Match**) |

---

## 6. Flashing & Packaging Notes

- **Raw 1 MB `.bin`**: Output `.bin` is a complete 1 MB SPI Flash image suitable for direct SPI programmers (e.g. CH341A) or MediaTek Flash utilities that accept raw `.bin` files.
- **Official `.EXE` Wrapper**: In `PIONEER-DVR-220L 1.01.EXE` (unpacked, no Authenticode signature), the raw 1 MB image is stored uncompressed immediately after the `[[[-->` marker at file offset `0x087CB2..0x187CB2`. Overwriting that exact 1 MB range with a verified rebuilt image produces a self-contained EXE flasher.
- **Verification**: Always run `mt1809-cdd verify <output.bin>` before flashing, and keep a backup of the original firmware image.

---

## 7. License

Licensed under the [MIT License](LICENSE).
