# odd-firmware-toolkit

[English](README.md) | 简体中文

**开源 Rust 光驱（ODD）固件逆向、解压、校验与字节级精确重压缩工具箱。**

> 此工作区支持 MT1809 和 MT1887 上的华硕 A814 固件布局。

---

## Workspace 包含工具

| Crate | 适用目标 | 状态 |
| :--- | :--- | :--- |
| [`mt1809-cdd`](crates/mt1809-cdd) | 联发科 `MT1809`（`CDD\x09`）1 MB Flash 固件解压、重压缩与校验工具 | 已验证逐比特一致（SHA-256 相同） |
| [`mt1887-cdd`](crates/mt1887-cdd) | 华硕 SDRW-08D2S-U MT1887 A814，1 MiB | 已在一个原厂镜像上验证逐字节一致。参见 [A814 使用说明](crates/mt1887-cdd/README.md) |

---

## 1. 适用范围（`mt1809-cdd`）

### 已实测验证
- **主控芯片**：联发科 MediaTek `MT1809`（8051 内核 + `CDD\x09` 硬件按页实时解压引擎，1 MB SPI Flash，`SIGN_180x`）
- **已验证固件**：
  - Pioneer `DVR-220L` Rev `1.01`（`2012-06-05`，QSI OEM `DDW-243S`，1 MB 裸 Flash 镜像）
  - Pioneer `DVR-220L` Rev `1.01`（`2012-10-25`，QSI OEM `DDW-243K`，1 MB 裸 Flash 镜像）

### 不适用范围
- **前代未压缩联发科主控**：例如 `MT1839`（Pioneer `DVR-219L` / QSI `DDW-242S`）以及 `MT1859`/`MT1868`/`MT1869`（Pioneer `DVR-218L` / QSI `DDW-241S`），这些机型采用 2 MB 未压缩明文固件，不含 `CDD\x09` 压缩流。
- **非 1 MB 或分区布局不同的 `CDD` 变体**：本工具针对标准 1 MB `MT1809` 布局（`0x00702C` 主区 `CDD\x09`、`0x0D0000` 写策略区 `CDD\x09`、480 条页索引）。
- **模板保留前提**：重压缩过程会保留模板固件的 28 KB Bootloader（`0x000000..0x006FFF`）、1,004 字节静态 Huffman 表（`0x007F4C..0x008337`）以及区域尾标（`09HZ` / `H5WS`）。

---

## 2. 核心特性

- **零外部依赖**：纯 Rust `std` 实现，Release 编译仅需 ~2–3 秒，产出独立单文件可执行程序。
- **完整 `CDD\x09` 解压**：将 1 MB Flash 镜像（`1,048,576` 字节）还原为 1.92 MB 明文（`1,966,080` 字节 = `1,600 KB` 主程序 + `320 KB` 写策略表），并对全部子块执行 **100% `CRC-8` 校验**。
- **三种重压缩策略**：
  - `--compat` *（默认 / 最大兼容模式）*：纯贪心最长匹配 LZ77（等长取最近距离）——与 MediaTek 官方原厂压缩器产出 **逐比特完全一致（全片 1,048,576 字节 SHA-256 相同）**。
  - `--keep-unchanged` *（别名 `--patch` / 增量透传模式）*：未修改的 1 KB 子块直接从模板原样逐字节透传，仅重压缩被修改过的页。若 32 KB 预设字典区（`Main[0x4000..0xBFFF]`）本身被改动，会自动关闭 `>= 48` 子块的透传以保证字典一致。
  - `--compact` *（紧凑模式）*：基于真实 Huffman 比特代价的惰性匹配 LZ77（使用与官方完全相同的指令子集，体积可再省 ~19 KB）。
- **自动重建索引与校验和**：
  - 自动重建 480 条主索引表（`0x00704C..0x007F4B`）与 80 条写策略镜像索引表（`0x0D0020..0x0D029F`）。
  - 自动更新分区头结束地址（`0x007020..0x007027`）。
  - 自动重算全部 1,872 个子块的 `CRC-8` 防错字节。
  - 自动配平主区（`0x0CFFFA`）与写策略区（`0x0EEFFA`）两处 16-bit 大端校验槽。
- **内置全量回环自检**：每次 `recompress` 在落盘前都会在内存中完整解压刚生成的 1 MB 镜像，确认与输入明文逐字节 100% 一致后才写入文件。

---

## 3. `MT1809 CDD\x09` 技术规范

### 3.1 1 MB SPI Flash 分区布局

| Flash 地址范围 | 大小 | 说明 |
| :--- | :--- | :--- |
| `0x000000 .. 0x006FFF` | 28 KB | 明文 8051 Bootloader（含 `SIGN_180x`） |
| `0x007000 .. 0x00702B` | 44 B | 分区头（`+0x20`：主区结束地址，`+0x24`：写策略区结束地址） |
| `0x00702C .. 0x00704B` | 32 B | 主程序 `CDD\x09` 压缩头 |
| `0x00704C .. 0x007F4B` | 3,840 B | 480 × 8 字节页索引表（`0..399` 主程序 + `400..479` 写策略镜像） |
| `0x007F4C .. 0x008337` | 1,004 B | 静态两级 Huffman 表（`502 × uint16_le`） |
| `0x008338 .. 0x0CFFF9` | ~818 KB | 主程序压缩子块（`0..1551`；`1552..1599` 为零长未映射 `0xFF`） |
| `0x0CFFFA .. 0x0CFFFF` | 6 B | 2 字节大端校验槽（`0x0CFFFA`）+ `"09HZ"` 尾标 |
| `0x0D0000 .. 0x0D001F` | 32 B | 写策略区 `CDD\x09` 压缩头（与 `0x00702C` 相同） |
| `0x0D0020 .. 0x0D029F` | 640 B | 80 × 8 字节写策略页索引表（与主索引 `400..479` 完全一致） |
| `0x0D02A0 .. 0x0EEFDF` | ~126 KB | 写策略压缩子块（`1600..1919`，解压后 320 KB） |
| `0x0EEFE0 .. 0x0EEFFF` | 32 B | 写策略尾信息 + 2 字节大端校验槽（`0x0EEFFA`）+ `"H5WS"` 尾标 |
| `0x0EF000 .. 0x0FFFFF` | 68 KB | NVRAM / 预留区（更新包中为 `0xFF` / `0x00`） |

### 3.2 压缩编码细节

1. **页索引项（64-bit 小端）**：
   - `bits[0..10]`、`bits[11..21]`、`bits[22..32]`、`bits[33..43]`：连续 4 个 1 KB 子块各自的 11-bit 压缩长度（`0..2047`）。
   - `bits[44..63]`：第 0 个子块的 20-bit Flash 起始地址。
2. **静态两级 Huffman 表（`502 × uint16_le`）**：
   - `0..127`：7-bit 一级查表（`(v >> 10)` 为码长 `3..7`；`v & 0x3FF` 为符号或二级树指针 `>= 0x19E`）。
   - `128..501`：二级树节点（`(v >> 10) == 0` 叶子、`1` 单比特分支、`2` 双比特分支，基址偏移 `0x19E`）。
   - 共 **286 个符号**：`0x000..0x0FF` 字面量、`0x100` 块结束符（EOB）、`0x101..0x11D` 与 RFC 1951 DEFLATE 一致的匹配长度表（`3..258` 字节，附加位 MSB-first）。
3. **扩展 LZ77 距离码与 32 KB 预设字典**：
   - 固定 5-bit 距离码（`0..31`）+ MSB-first 附加位：在标准 RFC 1951（`0..29`，覆盖 `1..32768`）基础上扩展了 `30`（基址 `32769`，14 位附加位）与 `31`（基址 `49153`，14 位附加位）。
   - 子块 `0..47`（`0x0000..0xBFFF`）以空窗口解压；子块 `>= 48`（含全部写策略子块 `1600..1919`）共享 32 KB 固定预设字典 `Main[0x4000..0xBFFF]`（对应 Bootloader 写入的 MMIO 寄存器 `0x822C = 0x00004000`）。
4. **每子块首字节校验（`blk[0]`）**：
   - `CRC-8`（多项式 `0x31`，初值 `0x00`），输入为 `24-bit 大端虚拟地址 (sub_idx * 1024) || 1024 字节明文`。

### 3.3 校验机制说明

已通过多版本固件交叉验证，并反汇编官方刷写器 `PIONEER-DVR-220L 1.01.EXE`（`0x00404857..0x004048FA`）确认：

- **Boot + Main 区**：`sum16_be(0x000000 .. 0x0CFFFC) == 0x0000`（由 `0x0CFFFA..0x0CFFFB` 配平）。计入 `"09HZ"` 尾标（`0x3039 + 0x485A = 0x7893`）后，`sum16_be(0x000000 .. 0x0D0000) == 0x7893`。
- **写策略区（WS）**：`sum16_be(0x0D0000 .. 0x0EEFFC) == 0x0000`（由 `0x0EEFFA..0x0EEFFB` 配平）。计入 `"H5WS"` 尾标（`0x4835 + 0x5753 = 0x9F88`）后，`sum16_be(0x0D0000 .. 0x0EF000) == 0x9F88`。
- **全片 1 MB**：加上后段预留区固定和（`0x8800`）后，`sum16_be(0x000000 .. 0x100000) == 0xA01B`。

---

## 4. 使用方法

### 编译
```powershell
cargo build --release
```

### 命令行用法
```powershell
# 查看分区头、压缩体积、镜像表与三段校验和
.\target\release\mt1809-cdd.exe inspect firmware_1mb.bin

# 校验全片 1,872 块 CRC-8 与区域校验和
.\target\release\mt1809-cdd.exe verify firmware_1mb.bin

# 解压 1 MB Flash 镜像为 1,966,080 字节明文
.\target\release\mt1809-cdd.exe decompress firmware_1mb.bin raw.bin

# 最大兼容模式重压缩（默认，与官方原厂字节级一致）
.\target\release\mt1809-cdd.exe recompress template_1mb.bin raw.bin rebuilt_1mb.bin --compat

# 增量透传模式（仅重压修改过的 1 KB 页，未修改页原样透传）
.\target\release\mt1809-cdd.exe recompress template_1mb.bin raw_mod.bin patched_1mb.bin --compat --keep-unchanged

# 紧凑模式（约比官方小 19 KB）
.\target\release\mt1809-cdd.exe recompress template_1mb.bin raw_mod.bin compact_1mb.bin --compact
```

### Rust 库调用示例
```rust
use mt1809_cdd::{decompress_firmware, recompress_firmware, Mode, RecompressOptions};

let fw_1mb = std::fs::read("fw_120605_DDW243S_1MB.bin")?;
let mut raw = decompress_firmware(&fw_1mb)?;
// ... 修改 `raw`（1,966,080 字节）...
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

## 5. 实测验证数据

在两版 Pioneer `DVR-220L` 1.01 固件上执行 `--compat` 全量重压缩（`passthrough = 0`）实测：

| 固件镜像 | 主区 / 写策略区压缩体积 | 解压耗时 | 重压缩 + 回环自检耗时 | 与官方原厂 SHA-256 比对 |
| :--- | :--- | :--- | :--- | :--- |
| `fw_120605_DDW243S_1MB.bin` | `749,867 B` / `63,030 B` | `17.9 ms` | `159.2 ms`（透传模式 `36.7 ms`） | `55B00888...AC8876`（**100% 一致**） |
| `fw_121025_DDW243K_1MB.bin` | `754,392 B` / `63,338 B` | `18.1 ms` | `156.2 ms` | `D8BF6103...C29431`（**100% 一致**） |

---

## 6. 刷写与封装说明

- **裸 1 MB `.bin`**：输出的 `.bin` 是完整的 1 MB SPI Flash 镜像，可直接用于 SPI 编程器（如 CH341A）或支持裸 `.bin` 的 MediaTek 刷写工具。
- **官方 `.EXE` 刷写器封装**：`PIONEER-DVR-220L 1.01.EXE` 未加壳、无 Authenticode 数字签名，其内嵌的 1 MB 固件原样存放在 `[[[-->` 标记之后的文件偏移 `0x087CB2..0x187CB2`。用校验通过的重压缩 1 MB 镜像原位覆盖该区间，即可重新封装为独立的 EXE 刷写器。
- **刷前建议**：刷写前务必运行 `mt1809-cdd verify <output.bin>` 确认所有校验通过，并妥善备份原始固件。

---

## 7. 开源协议

基于 [MIT License](LICENSE) 开源。
