//! Radiance RGBE（`.hdr`）解析：输出线性 RGBA16F 纯数据（M5 批次 E）。
//!
//! 只支持 `FORMAT=32-bit_rle_rgbe` 的 equirect 图像；不支持 OpenEXR。CPU 侧保持
//! 纯数据，GPU 上传由 `mir-render` 完成。

use crate::ImageError;

/// 解码后的 HDR 图像：逐像素线性 RGB + 不透明 alpha。
#[derive(Debug, Clone, PartialEq)]
pub struct HdrImageData {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` 个 f32，像素按行优先、从上到下排列。
    pub rgba16f: Vec<f32>,
}

impl HdrImageData {
    /// 校验尺寸与像素缓冲长度。
    pub fn new(width: u32, height: u32, rgba16f: Vec<f32>) -> Result<Self, ImageError> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| ImageError::Unsupported("HDR 图像尺寸溢出".to_string()))?;
        if rgba16f.len() != expected {
            return Err(ImageError::Corrupt(format!(
                "HDR RGBA 长度不匹配：期望 {expected}，实际 {}",
                rgba16f.len()
            )));
        }
        Ok(Self {
            width,
            height,
            rgba16f,
        })
    }

    /// 转换为 GPU `R16G16B16A16Sfloat` 可上传的小端字节流（f32 → binary16）。
    pub fn to_rgba16f_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.rgba16f.len() * 2);
        for component in &self.rgba16f {
            bytes.extend_from_slice(&f32_to_f16_bits(*component).to_ne_bytes());
        }
        bytes
    }
}

/// IEEE 754 binary32 → binary16（round-to-nearest-even，含次正规与溢出处理）。
fn f32_to_f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xFF) as i32;
    let mantissa = bits & 0x7F_FFFF;
    if exponent == 0xFF {
        return sign | if mantissa == 0 { 0x7C00 } else { 0x7E00 };
    }
    let mut exp = exponent - 127 + 15;
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let shifted = mantissa | 0x80_0000;
        let shift = 14 - exp;
        let mut half = shifted >> shift;
        let remainder = shifted & ((1_u32 << shift) - 1);
        let midpoint = 1_u32 << (shift - 1);
        if remainder > midpoint || (remainder == midpoint && half & 1 == 1) {
            half += 1;
        }
        return sign | half as u16;
    }
    let mut half = mantissa >> 13;
    let remainder = mantissa & 0x1FFF;
    if remainder > 0x1000 || (remainder == 0x1000 && half & 1 == 1) {
        half += 1;
        if half == 0x400 {
            half = 0;
            exp += 1;
        }
    }
    if exp >= 31 {
        return sign | 0x7C00;
    }
    sign | ((exp as u16) << 10) | half as u16
}

const MAX_DIMENSION: u32 = 32_767;

/// 解析 Radiance RGBE 字节流。
pub fn decode_hdr(bytes: &[u8]) -> Result<HdrImageData, ImageError> {
    let mut cursor = 0;
    let (magic, next) = next_line(bytes, cursor)?;
    cursor = next;
    if magic.trim_end() != "#?RADIANCE" {
        return Err(ImageError::Corrupt("HDR 缺少 #?RADIANCE 魔数".to_string()));
    }

    let mut has_rgbe_format = false;
    loop {
        let (line, next) = next_line(bytes, cursor)?;
        cursor = next;
        if line.trim().is_empty() {
            break;
        }
        if line.eq_ignore_ascii_case("FORMAT=32-bit_rle_rgbe") {
            has_rgbe_format = true;
        }
    }
    if !has_rgbe_format {
        return Err(ImageError::Unsupported(
            "仅支持 FORMAT=32-bit_rle_rgbe 的 HDR".to_string(),
        ));
    }

    let (resolution, next) = next_line(bytes, cursor)?;
    cursor = next;
    let (width, height, flip_y) = parse_resolution(resolution)?;
    let pixel_bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| ImageError::Unsupported("HDR 图像尺寸溢出".to_string()))?;

    let mut decoded_rows = Vec::with_capacity(height as usize);
    for _ in 0..height {
        let (rle, next) = decode_scanline(bytes, cursor, width)?;
        cursor = next;
        decoded_rows.push(rle);
    }
    if flip_y {
        decoded_rows.reverse();
    }

    let mut rgba16f = Vec::with_capacity(pixel_bytes);
    for row in decoded_rows {
        for [r, g, b, e] in row {
            let scale = if e == 0 {
                0.0
            } else {
                2.0_f32.powi(e as i32 - 136)
            };
            rgba16f.extend_from_slice(&[
                (r as f32 + 0.5) * scale,
                (g as f32 + 0.5) * scale,
                (b as f32 + 0.5) * scale,
                1.0,
            ]);
        }
    }
    HdrImageData::new(width, height, rgba16f)
}

/// 读取一行 ASCII 头，返回（不含换行的文本，下一行起始字节）。
fn next_line(bytes: &[u8], offset: usize) -> Result<(&str, usize), ImageError> {
    if offset >= bytes.len() {
        return Err(ImageError::Corrupt("HDR 头部意外结束".to_string()));
    }
    let tail = &bytes[offset..];
    let end = tail
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(tail.len(), |index| index + 1);
    let line = std::str::from_utf8(&tail[..end])
        .map_err(|error| ImageError::Corrupt(format!("HDR 头部非 ASCII：{error}")))?;
    Ok((line.trim_end_matches(['\n', '\r']), offset + end))
}

fn parse_resolution(line: &str) -> Result<(u32, u32, bool), ImageError> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() != 4 {
        return Err(ImageError::Corrupt(format!("HDR 分辨率行非法：{line}")));
    }
    let (vertical, height, horizontal, width) = (parts[0], parts[1], parts[2], parts[3]);
    let (v_axis, h_axis) = (vertical.get(1..), horizontal.get(1..));
    if v_axis != Some("Y") || h_axis != Some("X") {
        return Err(ImageError::Corrupt(format!("HDR 分辨率轴顺序非法：{line}")));
    }
    let height = height
        .parse::<u32>()
        .map_err(|_| ImageError::Corrupt(format!("HDR 高度非法：{height}")))?;
    let width = width
        .parse::<u32>()
        .map_err(|_| ImageError::Corrupt(format!("HDR 宽度非法：{width}")))?;
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(ImageError::Unsupported(format!(
            "HDR 尺寸不受支持：{width}x{height}"
        )));
    }
    Ok((width, height, vertical.starts_with('+')))
}

/// 解码一条扫描线；返回 `(像素数组, 下一条扫描线起始偏移)`。
fn decode_scanline(
    bytes: &[u8],
    offset: usize,
    width: u32,
) -> Result<(Vec<[u8; 4]>, usize), ImageError> {
    let width = width as usize;
    let is_rle = offset.checked_add(4).is_some_and(|end| {
        bytes.get(offset..end) == Some(&[2, 2, (width >> 8) as u8, width as u8])
    });
    if is_rle {
        let mut cursor = offset + 4;
        let mut row = vec![[0_u8; 4]; width];
        for channel in 0..4 {
            let mut written = 0;
            while written < width {
                let count = *bytes
                    .get(cursor)
                    .ok_or_else(|| ImageError::Corrupt("HDR RLE 扫描线意外结束".to_string()))?;
                cursor += 1;
                if count > 128 {
                    let value = *bytes
                        .get(cursor)
                        .ok_or_else(|| ImageError::Corrupt("HDR RLE 游程缺少像素值".to_string()))?;
                    cursor += 1;
                    let run = (count - 128) as usize;
                    if written + run > width {
                        return Err(ImageError::Corrupt(
                            "HDR RLE 游程超出扫描线宽度".to_string(),
                        ));
                    }
                    for pixel in &mut row[written..written + run] {
                        pixel[channel] = value;
                    }
                    written += run;
                } else {
                    let literal = count as usize;
                    if literal == 0 || written + literal > width {
                        return Err(ImageError::Corrupt("HDR RLE 字面段长度非法".to_string()));
                    }
                    let literal_bytes = bytes
                        .get(cursor..cursor + literal)
                        .ok_or_else(|| ImageError::Corrupt("HDR RLE 字面段数据不足".to_string()))?;
                    for (index, value) in literal_bytes.iter().enumerate() {
                        row[written + index][channel] = *value;
                    }
                    cursor += literal;
                    written += literal;
                }
            }
        }
        return Ok((row, cursor));
    }

    let length = width
        .checked_mul(4)
        .ok_or_else(|| ImageError::Unsupported("HDR 扫描线溢出".to_string()))?;
    let end = offset
        .checked_add(length)
        .ok_or_else(|| ImageError::Unsupported("HDR 扫描线溢出".to_string()))?;
    let data = bytes
        .get(offset..end)
        .ok_or_else(|| ImageError::Corrupt("HDR 非 RLE 扫描线数据不足".to_string()))?;
    let row = data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| [pixel[0], pixel[1], pixel[2], pixel[3]])
        .collect();
    Ok((row, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(width: u32, height: u32, vertical: &str) -> Vec<u8> {
        format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n{vertical} {height} +X {width}\n")
            .into_bytes()
    }

    #[test]
    fn parse_non_rle_pixels() {
        let mut bytes = header(2, 1, "-Y");
        bytes.extend_from_slice(&[128, 128, 128, 128, 0, 0, 0, 0]);
        let image = decode_hdr(&bytes).expect("RGBE");
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.rgba16f.len(), 8);
        assert!((image.rgba16f[0] - 0.5).abs() < 0.01);
        assert_eq!(image.rgba16f[3], 1.0);
        assert_eq!(image.rgba16f[4..8], [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn parse_rle_run_and_literal() {
        let mut bytes = header(3, 1, "-Y");
        bytes.extend_from_slice(&[2, 2, 0, 3]);
        // R 通道：2 个 128 的游程 + 1 个 0 字面量；其余通道全 128 游程。
        bytes.extend_from_slice(&[130, 128, 1, 0]);
        bytes.extend_from_slice(&[131, 128]);
        bytes.extend_from_slice(&[131, 128]);
        bytes.extend_from_slice(&[130, 128, 1, 0]);
        let image = decode_hdr(&bytes).expect("RLE RGBE");
        let pixel = |x: usize| &image.rgba16f[x * 4..x * 4 + 4];
        assert!((pixel(0)[0] - 0.5).abs() < 0.01);
        assert!((pixel(1)[0] - 0.5).abs() < 0.01);
        assert!(pixel(2)[0] < 0.01);
        assert!((pixel(2)[3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn plus_y_flips_rows() {
        let mut bytes = header(1, 2, "+Y");
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        bytes.extend_from_slice(&[128, 128, 128, 128]);
        let image = decode_hdr(&bytes).expect("RGBE");
        assert!(image.rgba16f[0] > 0.0);
        assert_eq!(image.rgba16f[4], 0.0);
    }

    fn push_rle_channel(bytes: &mut Vec<u8>, width: usize, value: u8) {
        let mut remaining = width;
        while remaining > 0 {
            let run = remaining.min(127);
            bytes.push(128 + run as u8);
            bytes.push(value);
            remaining -= run;
        }
    }

    fn compressed_rle_fixture(width: usize, height: usize, value: u8) -> Vec<u8> {
        let mut bytes = header(width as u32, height as u32, "-Y");
        for _ in 0..height {
            bytes.extend_from_slice(&[2, 2, (width >> 8) as u8, width as u8]);
            for _ in 0..4 {
                push_rle_channel(&mut bytes, width, value);
            }
        }
        bytes
    }

    #[test]
    fn highly_compressed_rle_is_accepted() {
        let bytes = compressed_rle_fixture(256, 16, 128);
        let raw_pixel_bytes = 256 * 16 * 4;
        assert!(bytes.len() < raw_pixel_bytes + 200);
        let image = decode_hdr(&bytes).expect("compressed RGBE");
        assert_eq!((image.width, image.height), (256, 16));
        assert_eq!(image.rgba16f.len(), raw_pixel_bytes);
        assert!((image.rgba16f[0] - 0.5).abs() < 0.01);
        assert!((image.rgba16f[raw_pixel_bytes - 4] - 0.5).abs() < 0.01);
        assert_eq!(image.rgba16f[3], 1.0);
    }

    #[test]
    fn truncated_rle_is_an_error() {
        let mut bytes = compressed_rle_fixture(256, 16, 128);
        bytes.pop();
        assert!(matches!(decode_hdr(&bytes), Err(ImageError::Corrupt(_))));
    }

    #[test]
    fn rgba16f_bytes_are_binary16() {
        let image = HdrImageData::new(1, 1, vec![0.0, 0.5, 1.0, 6.0]).unwrap();
        let bytes = image.to_rgba16f_bytes();
        assert_eq!(bytes.len(), 8);
        let half = |index: usize| u16::from_ne_bytes([bytes[index * 2], bytes[index * 2 + 1]]);
        assert_eq!(half(0), 0x0000);
        assert_eq!(half(1), 0x3800);
        assert_eq!(half(2), 0x3C00);
        assert_eq!(half(3) & 0x7C00, 0x4400);
    }

    #[test]
    fn malformed_inputs_are_errors() {
        assert!(matches!(
            decode_hdr(b"not hdr"),
            Err(ImageError::Corrupt(_))
        ));
        let mut no_format = b"#?RADIANCE\n\n-Y 1 +X 1\n\0\0\0\0".to_vec();
        assert!(matches!(
            decode_hdr(&no_format),
            Err(ImageError::Unsupported(_))
        ));
        no_format = header(1, 1, "-Y");
        assert!(matches!(
            decode_hdr(&no_format),
            Err(ImageError::Corrupt(_))
        ));
        let mut bad_axis = header(1, 1, "-X");
        bad_axis.extend_from_slice(&[0, 0, 0, 0]);
        assert!(matches!(decode_hdr(&bad_axis), Err(ImageError::Corrupt(_))));
    }
}
