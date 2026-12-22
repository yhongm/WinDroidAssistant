//! 纯 Rust 实现的 ISO/IEC 18004 二维码编码器（Byte 模式，纠错等级 L，版本 1..=5）
//! 以及 Android 11+ ADB 无线调试扫码配对载荷生成器。
//!
//! Android 开发者选项「使用二维码配对设备」标准格式：
//! `WIFI:T:ADB;S:<service_name>;P:<6_to_8_digit_code>;;`

use std::time::{SystemTime, UNIX_EPOCH};

const QUIET_ZONE: usize = 4;

/// 一次无线扫码配对会话的凭据与渲染像素。
#[derive(Clone, Debug)]
pub struct AdbQrSession {
    pub service_name: String,
    pub pairing_code: String,
    pub payload: String,
    pub image_size: u32,
    pub rgba: Vec<u8>,
}

impl AdbQrSession {
    /// 生成新的随机配对服务名与 6 位数字配对码，并渲染为带静区的 RGBA 二维码图像。
    pub fn generate(seed_counter: u64) -> Result<Self, &'static str> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        let mixed = splitmix64(nanos ^ seed_counter.wrapping_mul(0xBF58_476D_1CE4_E5B9));
        let suffix = (mixed & 0xFFFF_FFFF) as u32;
        let code_num = 100_000 + ((mixed >> 32) % 900_000) as u32;

        let service_name = format!("winadb-{suffix:08x}");
        let pairing_code = format!("{code_num:06}");
        Self::from_credentials(service_name, pairing_code, 7)
    }

    pub fn from_credentials(
        service_name: String,
        pairing_code: String,
        module_px: u32,
    ) -> Result<Self, &'static str> {
        let payload = format!("WIFI:T:ADB;S:{service_name};P:{pairing_code};;");
        let matrix = QrMatrix::encode_byte_l(payload.as_bytes())?;
        let (image_size, rgba) = matrix.to_rgba(module_px.max(2));
        Ok(Self {
            service_name,
            pairing_code,
            payload,
            image_size,
            rgba,
        })
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// 单块 Reed-Solomon 的版本参数（ISO/IEC 18004 表 9，ECC Level L）。
struct VersionSpec {
    version: usize,
    data_codewords: usize,
    ec_codewords: usize,
}

const SPECS_L: [VersionSpec; 5] = [
    VersionSpec {
        version: 1,
        data_codewords: 19,
        ec_codewords: 7,
    },
    VersionSpec {
        version: 2,
        data_codewords: 34,
        ec_codewords: 10,
    },
    VersionSpec {
        version: 3,
        data_codewords: 55,
        ec_codewords: 15,
    },
    VersionSpec {
        version: 4,
        data_codewords: 80,
        ec_codewords: 20,
    },
    VersionSpec {
        version: 5,
        data_codewords: 108,
        ec_codewords: 26,
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }

    /// 编码最多 106 字节的数据为 ECC Level L 的二维码矩阵。
    pub fn encode_byte_l(data: &[u8]) -> Result<Self, &'static str> {
        let spec = SPECS_L
            .iter()
            .find(|s| data.len() + 2 <= s.data_codewords)
            .ok_or("二维码载荷过长（超出 Version 5-L 容量）")?;

        let mut codewords = build_data_codewords(data, spec.data_codewords);
        let ecc = reed_solomon_remainder(&codewords, spec.ec_codewords);
        codewords.extend_from_slice(&ecc);

        let size = 17 + 4 * spec.version;
        let mut base = vec![false; size * size];
        let mut is_function = vec![false; size * size];

        draw_function_patterns(spec.version, size, &mut base, &mut is_function);
        place_data_bits(size, &codewords, &mut base, &is_function);

        let mut best_mask = 0u8;
        let mut best_penalty = u32::MAX;
        let mut best_modules = base.clone();

        for mask in 0..8u8 {
            let mut candidate = base.clone();
            apply_mask(size, mask, &mut candidate, &is_function);
            draw_format_bits(size, mask, &mut candidate);
            let score = penalty_score(size, &candidate);
            if score < best_penalty {
                best_penalty = score;
                best_mask = mask;
                best_modules = candidate;
            }
        }
        let _ = best_mask;

        Ok(Self {
            size,
            modules: best_modules,
        })
    }

    /// 渲染为带白色静区的 RGBA 图像，确保在深色界面上手机相机也能高对比度识别。
    pub fn to_rgba(&self, scale: u32) -> (u32, Vec<u8>) {
        let padded = self.size + QUIET_ZONE * 2;
        let px_size = (padded as u32) * scale;
        let mut rgba = vec![255u8; (px_size * px_size * 4) as usize];

        for my in 0..self.size {
            for mx in 0..self.size {
                if !self.get(mx, my) {
                    continue;
                }
                let start_x = ((mx + QUIET_ZONE) as u32) * scale;
                let start_y = ((my + QUIET_ZONE) as u32) * scale;
                for dy in 0..scale {
                    for dx in 0..scale {
                        let idx = (((start_y + dy) * px_size + (start_x + dx)) * 4) as usize;
                        rgba[idx] = 16;
                        rgba[idx + 1] = 20;
                        rgba[idx + 2] = 24;
                        rgba[idx + 3] = 255;
                    }
                }
            }
        }
        (px_size, rgba)
    }
}

fn build_data_codewords(payload: &[u8], capacity: usize) -> Vec<u8> {
    let mut bits = Vec::with_capacity(capacity * 8);
    // Byte mode indicator: 0100
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, payload.len() as u32, 8);
    for &byte in payload {
        push_bits(&mut bits, u32::from(byte), 8);
    }
    let max_bits = capacity * 8;
    let terminator = 4.min(max_bits.saturating_sub(bits.len()));
    bits.extend(std::iter::repeat_n(false, terminator));
    while bits.len() % 8 != 0 {
        bits.push(false);
    }

    let mut out = Vec::with_capacity(capacity);
    for chunk in bits.chunks_exact(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        out.push(byte);
    }
    let pads = [0xECu8, 0x11u8];
    let mut pad_idx = 0;
    while out.len() < capacity {
        out.push(pads[pad_idx % 2]);
        pad_idx += 1;
    }
    out
}

fn push_bits(out: &mut Vec<bool>, val: u32, count: usize) {
    for shift in (0..count).rev() {
        out.push(((val >> shift) & 1) != 0);
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            product ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    product
}

fn reed_solomon_generator(degree: usize) -> Vec<u8> {
    // 返回首项系数为 1 之后的 `degree` 个低次项系数（高次到常数项）
    let mut poly = vec![0u8; degree];
    poly[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for i in 0..degree {
            let next = if i + 1 < degree { poly[i + 1] } else { 0 };
            poly[i] = gf_mul(poly[i], root) ^ next;
        }
        root = gf_mul(root, 0x02);
    }
    poly
}

fn reed_solomon_remainder(data: &[u8], degree: usize) -> Vec<u8> {
    let generator = reed_solomon_generator(degree);
    let mut result = vec![0u8; degree];
    for &byte in data {
        let factor = byte ^ result[0];
        result.rotate_left(1);
        result[degree - 1] = 0;
        for (slot, &coeff) in result.iter_mut().zip(generator.iter()) {
            *slot ^= gf_mul(coeff, factor);
        }
    }
    result
}

fn set_function(
    size: usize,
    x: usize,
    y: usize,
    dark: bool,
    modules: &mut [bool],
    is_function: &mut [bool],
) {
    let idx = y * size + x;
    modules[idx] = dark;
    is_function[idx] = true;
}

fn draw_finder(size: usize, cx: isize, cy: isize, modules: &mut [bool], is_function: &mut [bool]) {
    for dy in -4..=4isize {
        for dx in -4..=4isize {
            let x = cx + dx;
            let y = cy + dy;
            if x >= 0 && y >= 0 && (x as usize) < size && (y as usize) < size {
                let dist = dx.abs().max(dy.abs());
                let dark = dist != 2 && dist != 4;
                set_function(size, x as usize, y as usize, dark, modules, is_function);
            }
        }
    }
}

fn draw_alignment(
    size: usize,
    cx: usize,
    cy: usize,
    modules: &mut [bool],
    is_function: &mut [bool],
) {
    for dy in -2..=2isize {
        for dx in -2..=2isize {
            let dist = dx.abs().max(dy.abs());
            let x = (cx as isize + dx) as usize;
            let y = (cy as isize + dy) as usize;
            set_function(size, x, y, dist != 1, modules, is_function);
        }
    }
}

fn draw_function_patterns(
    version: usize,
    size: usize,
    modules: &mut [bool],
    is_function: &mut [bool],
) {
    // 三个定位图案（含 1 格白色分隔区）
    draw_finder(size, 3, 3, modules, is_function);
    draw_finder(size, (size - 4) as isize, 3, modules, is_function);
    draw_finder(size, 3, (size - 4) as isize, modules, is_function);

    // 时序图案
    for i in 8..(size - 8) {
        let dark = i % 2 == 0;
        set_function(size, i, 6, dark, modules, is_function);
        set_function(size, 6, i, dark, modules, is_function);
    }

    // 校正图案（Version 2..=5 仅右下角一个不与定位图案重叠的校正点）
    if version >= 2 {
        draw_alignment(size, size - 7, size - 7, modules, is_function);
    }

    // 固定暗模块
    set_function(size, 8, 4 * version + 9, true, modules, is_function);

    // 预留 15 位格式信息区域
    for i in 0..9 {
        if i != 6 {
            is_function[8 * size + i] = true;
            is_function[i * size + 8] = true;
        }
    }
    for i in 0..8 {
        is_function[8 * size + (size - 1 - i)] = true;
    }
    for i in 0..7 {
        is_function[(size - 1 - i) * size + 8] = true;
    }
}

fn place_data_bits(size: usize, codewords: &[u8], modules: &mut [bool], is_function: &[bool]) {
    let total_bits = codewords.len() * 8;
    let mut bit_idx = 0usize;
    let mut right = (size - 1) as isize;
    let mut upward = true;

    while right >= 1 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..size {
            let y = if upward { size - 1 - step } else { step };
            for dx in 0..2isize {
                let x = (right - dx) as usize;
                let idx = y * size + x;
                if is_function[idx] {
                    continue;
                }
                let dark = if bit_idx < total_bits {
                    ((codewords[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1) != 0
                } else {
                    false
                };
                modules[idx] = dark;
                bit_idx += 1;
            }
        }
        upward = !upward;
        right -= 2;
    }
}

fn mask_bit(mask: u8, y: usize, x: usize) -> bool {
    match mask {
        0 => (y + x).is_multiple_of(2),
        1 => y.is_multiple_of(2),
        2 => x.is_multiple_of(3),
        3 => (y + x).is_multiple_of(3),
        4 => (y / 2 + x / 3).is_multiple_of(2),
        5 => (y * x) % 2 + (y * x) % 3 == 0,
        6 => ((y * x) % 2 + (y * x) % 3).is_multiple_of(2),
        _ => ((y + x) % 2 + (y * x) % 3).is_multiple_of(2),
    }
}

fn apply_mask(size: usize, mask: u8, modules: &mut [bool], is_function: &[bool]) {
    for y in 0..size {
        for x in 0..size {
            let idx = y * size + x;
            if !is_function[idx] && mask_bit(mask, y, x) {
                modules[idx] = !modules[idx];
            }
        }
    }
}

/// 计算 ECC Level L（格式指示 `01`）与指定掩码对应的 15 位 BCH 格式信息码字。
pub fn format_bits_l(mask: u8) -> u16 {
    let data = (0b01u16 << 3) | u16::from(mask & 0x07);
    let mut rem = data << 10;
    for bit in (10..15).rev() {
        if ((rem >> bit) & 1) != 0 {
            rem ^= 0x537 << (bit - 10);
        }
    }
    ((data << 10) | rem) ^ 0x5412
}

fn draw_format_bits(size: usize, mask: u8, modules: &mut [bool]) {
    let bits = format_bits_l(mask);
    let bit = |i: u8| ((bits >> i) & 1) != 0;

    // 左上水平方向（bit 14 -> bit 7）
    let top_left_x = [0usize, 1, 2, 3, 4, 5, 7, 8];
    for (idx, &x) in top_left_x.iter().enumerate() {
        modules[8 * size + x] = bit(14 - idx as u8);
    }
    // 左上垂直方向（bit 6 -> bit 0）
    let top_left_y = [7usize, 5, 4, 3, 2, 1, 0];
    for (idx, &y) in top_left_y.iter().enumerate() {
        modules[y * size + 8] = bit(6 - idx as u8);
    }

    // 左下垂直方向（bit 14 -> bit 8）
    for i in 0..7usize {
        modules[(size - 1 - i) * size + 8] = bit(14 - i as u8);
    }
    // 右上水平方向（bit 7 -> bit 0）
    for i in 0..8usize {
        modules[8 * size + (size - 8 + i)] = bit(7 - i as u8);
    }
}

fn penalty_score(size: usize, modules: &[bool]) -> u32 {
    let mut penalty = 0u32;

    // 规则 1：同行/同列连续 >=5 同色模块
    for y in 0..size {
        penalty += line_run_penalty((0..size).map(|x| modules[y * size + x]));
    }
    for x in 0..size {
        penalty += line_run_penalty((0..size).map(|y| modules[y * size + x]));
    }

    // 规则 2：2x2 同色块
    for y in 0..(size - 1) {
        for x in 0..(size - 1) {
            let c = modules[y * size + x];
            if modules[y * size + x + 1] == c
                && modules[(y + 1) * size + x] == c
                && modules[(y + 1) * size + x + 1] == c
            {
                penalty += 3;
            }
        }
    }

    // 规则 4：暗模块比例偏离 50%
    let dark_count = modules.iter().filter(|&&m| m).count() as u32;
    let total = (size * size) as u32;
    let k = (dark_count * 20).abs_diff(total * 10) / total;
    penalty += k * 10;

    penalty
}

fn line_run_penalty(iter: impl Iterator<Item = bool>) -> u32 {
    let mut penalty = 0u32;
    let mut prev = None;
    let mut run = 0u32;
    for cell in iter {
        if Some(cell) == prev {
            run += 1;
        } else {
            if run >= 5 {
                penalty += 3 + (run - 5);
            }
            prev = Some(cell);
            run = 1;
        }
    }
    if run >= 5 {
        penalty += 3 + (run - 5);
    }
    penalty
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_info_matches_iso_18004_annex_c() {
        // ISO/IEC 18004 Annex C Table C.1: ECC L (01), Mask 0 (000) -> 0x77C4
        assert_eq!(format_bits_l(0), 0x77C4);
        // ECC L (01), Mask 1 (001) -> 0x72F3
        assert_eq!(format_bits_l(1), 0x72F3);
    }

    #[test]
    fn generates_valid_adb_wifi_qr_session() {
        let session = AdbQrSession::generate(1).expect("qr session");
        assert!(session.payload.starts_with("WIFI:T:ADB;S:winadb-"));
        assert!(session.payload.ends_with(";;"));
        assert_eq!(session.pairing_code.len(), 6);
        assert!(session.pairing_code.chars().all(|c| c.is_ascii_digit()));
        assert!(session.image_size > 100);
        assert_eq!(
            session.rgba.len(),
            (session.image_size * session.image_size * 4) as usize
        );
    }

    #[test]
    fn qr_matrix_preserves_finder_and_dark_module() {
        let matrix =
            QrMatrix::encode_byte_l(b"WIFI:T:ADB;S:winadb-12345678;P:654321;;").expect("encode");
        // 39 bytes -> Version 3-L (29x29)
        assert_eq!(matrix.size, 29);
        // Top-left finder corners and center must be dark
        assert!(matrix.get(0, 0));
        assert!(matrix.get(6, 0));
        assert!(matrix.get(0, 6));
        assert!(matrix.get(3, 3));
        // Separator must be light
        assert!(!matrix.get(7, 0));
        assert!(!matrix.get(0, 7));
        // Dark module at (8, 4*3 + 9) = (8, 21)
        assert!(matrix.get(8, 21));
    }
}
