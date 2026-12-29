# mt1887-cdd

Offline CDD codec for a 1 MiB ASUS SDRW-08D2S-U MT1887 A814 flash dump.
Only this layout has been tested. Use a local dump and new output paths.
Full dumps can include drive-specific identifiers.

From the workspace root, run

```sh
cargo build --release -p mt1887-cdd
tool=target/release/mt1887-cdd
"$tool" verify original.bin
"$tool" decompress original.bin decoded.bin
"$tool" recompress original.bin decoded.bin rebuilt.bin
cmp original.bin rebuilt.bin
```

The decoded payload is 1,900,544 bytes. The first 20 KiB supply the preset
dictionary for subsequent 1 KiB blocks. The A814 encoder searches back up to
19 KiB and can defer one match by one byte. Its distance-dependent thresholds
were inferred from a stock image. Other firmware versions may differ.

Recompression uses the template for the Huffman table, layout and unencoded
regions. It regenerates all 1,856 blocks, CRC-8 bytes, both indexes and the
partition ends. It checks the resulting plaintext and rejects growth into
occupied space. The bootloader and device data stay in the template.

`verify` decodes with CRC checks, recompresses, and compares every byte of the
1 MiB image. A valid stream produced by another encoder can fail this exact
comparison. No outer checksum repair, hardware installation or bootability
check is provided for edited payloads.

## Per-block compression

The library function `recompress_with_policy(template, raw, |n| ...)` accepts
a zero-based 1 KiB block index and expects a `BlockMode` choice of `A814`,
`Compat` (greedy) or `Compact` (cost-aware). The CLI and `recompress_firmware`
keep the stock A814 strategy. Custom policies may shift compressed offsets.
Use `subblock_ranges` on both images to check any required layout constraints.
