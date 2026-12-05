use std::env;
use std::fs;
use std::process;
use std::time::Instant;

use mt1809_cdd::{
    decompress_firmware, inspect_firmware, recompress_firmware, Mode, RecompressOptions,
    TARGET_BOOT_MAIN_SUM, TARGET_FULL_SUM, TARGET_WS_SUM,
};

fn usage() -> ! {
    eprintln!(
        "mt1809-cdd - MediaTek MT1809 CDD\\x09 Firmware Decompressor & Recompressor\n\n\
         Usage:\n\
           mt1809-cdd inspect    <firmware_1mb.bin>\n\
           mt1809-cdd verify     <firmware_1mb.bin>\n\
           mt1809-cdd decompress <firmware_1mb.bin> <output_raw.bin>\n\
           mt1809-cdd recompress <template_1mb.bin> <input_raw.bin> <output_1mb.bin> [flags]\n\n\
         Recompress flags:\n\
           --compat          (default) Official-matching greedy longest-match LZ77\n\
           --compact         Cost-aware lazy LZ77 (~19 KB smaller)\n\
           --keep-unchanged  Incremental passthrough: copy unmodified 1 KB sub-blocks verbatim"
    );
    process::exit(1);
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        usage();
    }

    let t0 = Instant::now();
    match args[1].as_str() {
        "inspect" => {
            let fw = fs::read(&args[2]).unwrap_or_else(|e| die(&format!("read failed: {e}")));
            let info = inspect_firmware(&fw).unwrap_or_else(|e| die(&e));
            println!("=== MT1809 CDD\\x09 Firmware Info: {} ===", args[2]);
            println!(
                "  Huffman table   : {} entries ({} bytes, 0x007F4C..0x{:06X})",
                info.huff_table_entries,
                info.huff_table_entries * 2,
                info.main_data_start
            );
            println!(
                "  Main compressed : {:7} bytes (start=0x{:06X}, end=0x{:06X}, {} non-zero sub-blocks)",
                info.main_compressed_bytes,
                info.main_data_start,
                info.main_end_hdr,
                info.main_non_zero_subblocks
            );
            println!(
                "  WS   compressed : {:7} bytes (end=0x{:06X}, {} non-zero sub-blocks)",
                info.ws_compressed_bytes, info.ws_end_hdr, info.ws_non_zero_subblocks
            );
            println!(
                "  WS index mirror : {}",
                if info.ws_mirror_matches { "OK" } else { "MISMATCH" }
            );
            println!(
                "  Checksum Boot+Main : 0x{:04X} (expected 0x{:04X}) {}",
                info.boot_main_sum,
                TARGET_BOOT_MAIN_SUM,
                if info.boot_main_sum == TARGET_BOOT_MAIN_SUM { "OK" } else { "FAIL" }
            );
            println!(
                "  Checksum WS        : 0x{:04X} (expected 0x{:04X}) {}",
                info.ws_sum,
                TARGET_WS_SUM,
                if info.ws_sum == TARGET_WS_SUM { "OK" } else { "FAIL" }
            );
            println!(
                "  Checksum Full 1 MB : 0x{:04X} (expected 0x{:04X}) {}",
                info.full_sum,
                TARGET_FULL_SUM,
                if info.full_sum == TARGET_FULL_SUM { "OK" } else { "FAIL" }
            );
        }
        "verify" => {
            let fw = fs::read(&args[2]).unwrap_or_else(|e| die(&format!("read failed: {e}")));
            let info = inspect_firmware(&fw).unwrap_or_else(|e| die(&e));
            let raw = decompress_firmware(&fw).unwrap_or_else(|e| die(&e));
            let ok = info.ws_mirror_matches
                && info.boot_main_sum == TARGET_BOOT_MAIN_SUM
                && info.ws_sum == TARGET_WS_SUM
                && info.full_sum == TARGET_FULL_SUM;
            println!(
                "VERIFY {}: {} bytes decoded, all {} non-zero CRC-8 OK, checksums={} ({:.1} ms)",
                if ok { "PASS" } else { "FAIL" },
                raw.len(),
                info.main_non_zero_subblocks + info.ws_non_zero_subblocks,
                if ok { "OK" } else { "MISMATCH" },
                t0.elapsed().as_secs_f64() * 1000.0
            );
            if !ok {
                process::exit(2);
            }
        }
        "decompress" => {
            if args.len() != 4 {
                usage();
            }
            let fw = fs::read(&args[2]).unwrap_or_else(|e| die(&format!("read failed: {e}")));
            let raw = decompress_firmware(&fw).unwrap_or_else(|e| die(&e));
            fs::write(&args[3], &raw).unwrap_or_else(|e| die(&format!("write failed: {e}")));
            println!(
                "Decompressed {} -> {} ({} bytes, all CRC-8 verified, {:.1} ms)",
                args[2],
                args[3],
                raw.len(),
                t0.elapsed().as_secs_f64() * 1000.0
            );
        }
        "recompress" => {
            if args.len() < 5 {
                usage();
            }
            let mut opts = RecompressOptions::default();
            for flag in &args[5..] {
                match flag.as_str() {
                    "--compat" => opts.mode = Mode::Compat,
                    "--compact" => opts.mode = Mode::Compact,
                    "--keep-unchanged" | "--patch" => opts.keep_unchanged = true,
                    other => die(&format!("unknown flag: {other}")),
                }
            }
            let tpl = fs::read(&args[2]).unwrap_or_else(|e| die(&format!("read template failed: {e}")));
            let raw = fs::read(&args[3]).unwrap_or_else(|e| die(&format!("read raw failed: {e}")));
            let (new_fw, stats) = recompress_firmware(&tpl, &raw, opts).unwrap_or_else(|e| die(&e));
            // Built-in round-trip self-check before writing!
            let check = decompress_firmware(&new_fw)
                .unwrap_or_else(|e| die(&format!("internal round-trip decode failed: {e}")));
            if check != raw {
                die("internal round-trip mismatch: decompressed bytes differ from input!");
            }
            let info = inspect_firmware(&new_fw).unwrap_or_else(|e| die(&e));
            fs::write(&args[4], &new_fw).unwrap_or_else(|e| die(&format!("write failed: {e}")));
            println!(
                "Recompressed [{:?}{}] {} -> {}\n  \
                 Main={} B (end=0x{:06X}), WS={} B (end=0x{:06X})\n  \
                 Sub-blocks: passthrough={}, recompressed={}, zero={}\n  \
                 Checksums: Boot+Main=0x{:04X}, WS=0x{:04X}, Full=0x{:04X} | round-trip 100% MATCH ({:.1} ms)",
                opts.mode,
                if opts.keep_unchanged { "+passthrough" } else { "" },
                args[3],
                args[4],
                info.main_compressed_bytes,
                info.main_end_hdr,
                info.ws_compressed_bytes,
                info.ws_end_hdr,
                stats.passthrough_subblocks,
                stats.recompressed_subblocks,
                stats.zero_len_subblocks,
                info.boot_main_sum,
                info.ws_sum,
                info.full_sum,
                t0.elapsed().as_secs_f64() * 1000.0
            );
        }
        _ => usage(),
    }
}

fn die(msg: &str) -> ! {
    eprintln!("ERROR: {msg}");
    process::exit(1);
}
