//! KTX2 纯数据到渲染纹理纯数据的转换。
//!
//! `mir-render` 不依赖 `mir-image`，而 `mir-asset` 同时依赖两者，
//! 因此转换函数放在资产层，避免渲染层接触 KTX2 解析细节。

use mir_image::{Ktx2Data, VK_FORMAT_R8G8B8A8_SRGB, VK_FORMAT_R8G8B8A8_UNORM};
use mir_render::{ImageFormat, MipRange, TextureData, TextureDataError};

/// 将 2D 单图 KTX2 数据转换为 GPU 可上传的 [`TextureData`]。
pub fn texture_data_from_ktx2(data: &Ktx2Data) -> Result<TextureData, TextureDataError> {
    let format = match data.vk_format {
        VK_FORMAT_R8G8B8A8_UNORM => ImageFormat::R8G8B8A8Unorm,
        VK_FORMAT_R8G8B8A8_SRGB => ImageFormat::R8G8B8A8Srgb,
        _ => return Err(TextureDataError::UnsupportedFormat(data.vk_format)),
    };
    if data.array_layers != 1 || data.face_count != 1 {
        return Err(TextureDataError::UnsupportedTextureLayout {
            array_layers: data.array_layers,
            face_count: data.face_count,
        });
    }
    if data.mip_levels as usize != data.mip_data.len() {
        return Err(TextureDataError::MipCountMismatch {
            declared: data.mip_levels,
            actual: data.mip_data.len(),
        });
    }

    let mut mip_data = Vec::with_capacity(data.mip_data.len());
    for (level, mip) in data.mip_data.iter().enumerate() {
        let offset = usize::try_from(mip.offset).map_err(|_| TextureDataError::MipRangeError {
            level,
            offset: mip.offset,
            length: mip.length,
        })?;
        let length = usize::try_from(mip.length).map_err(|_| TextureDataError::MipRangeError {
            level,
            offset: mip.offset,
            length: mip.length,
        })?;
        mip_data.push(MipRange { offset, length });
    }

    TextureData::new(
        format,
        data.width,
        data.height,
        mip_data,
        data.bytes.clone(),
    )
}

#[cfg(test)]
mod tests {
    use mir_image::parse_ktx2;

    use super::*;

    const KTX2_IDENTIFIER: [u8; 12] = [
        0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
    ];
    const HEADER_SIZE: usize = 80;
    const LEVEL_SIZE: usize = 24;

    fn ktx2_fixture(vk_format: u32, width: u32, height: u32, payload_len: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; HEADER_SIZE + LEVEL_SIZE + payload_len];
        bytes[..12].copy_from_slice(&KTX2_IDENTIFIER);
        bytes[12..16].copy_from_slice(&vk_format.to_le_bytes());
        bytes[16..20].copy_from_slice(&4u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&width.to_le_bytes());
        bytes[24..28].copy_from_slice(&height.to_le_bytes());
        bytes[32..36].copy_from_slice(&1u32.to_le_bytes());
        bytes[36..40].copy_from_slice(&1u32.to_le_bytes());
        bytes[40..44].copy_from_slice(&1u32.to_le_bytes());
        let payload_start = HEADER_SIZE as u64 + LEVEL_SIZE as u64;
        bytes[HEADER_SIZE..HEADER_SIZE + 8].copy_from_slice(&payload_start.to_le_bytes());
        bytes[HEADER_SIZE + 8..HEADER_SIZE + 16]
            .copy_from_slice(&(payload_len as u64).to_le_bytes());
        bytes
    }

    fn manually_constructed(format: u32) -> Ktx2Data {
        Ktx2Data {
            width: 2,
            height: 2,
            vk_format: format,
            mip_levels: 1,
            array_layers: 1,
            face_count: 1,
            mip_data: vec![mir_image::Ktx2Mip {
                offset: 0,
                length: 16,
            }],
            bytes: vec![0; 16],
        }
    }

    #[test]
    fn unorm_and_srgb_convert_to_expected_format() {
        let unorm = parse_ktx2(&ktx2_fixture(VK_FORMAT_R8G8B8A8_UNORM, 8, 4, 128)).unwrap();
        let texture = texture_data_from_ktx2(&unorm).expect("UNORM 转换");
        assert_eq!(texture.format, ImageFormat::R8G8B8A8Unorm);
        assert_eq!((texture.width, texture.height), (8, 4));
        assert_eq!(texture.mip_data.len(), 1);
        assert!(texture.is_valid());

        let srgb = parse_ktx2(&ktx2_fixture(VK_FORMAT_R8G8B8A8_SRGB, 8, 4, 128)).unwrap();
        let texture = texture_data_from_ktx2(&srgb).expect("SRGB 转换");
        assert_eq!(texture.format, ImageFormat::R8G8B8A8Srgb);
        assert!(texture.is_valid());
    }

    #[test]
    fn invalid_format_and_layout_are_rejected() {
        let mut invalid_format = manually_constructed(131);
        invalid_format.vk_format = 999;
        assert!(matches!(
            texture_data_from_ktx2(&invalid_format),
            Err(TextureDataError::UnsupportedFormat(999))
        ));

        let mut layered = manually_constructed(VK_FORMAT_R8G8B8A8_UNORM);
        layered.array_layers = 2;
        assert!(matches!(
            texture_data_from_ktx2(&layered),
            Err(TextureDataError::UnsupportedTextureLayout { .. })
        ));

        let mut cubemap = manually_constructed(VK_FORMAT_R8G8B8A8_UNORM);
        cubemap.face_count = 6;
        assert!(matches!(
            texture_data_from_ktx2(&cubemap),
            Err(TextureDataError::UnsupportedTextureLayout { .. })
        ));
    }

    #[test]
    fn mismatched_mip_count_and_bad_ranges_are_rejected() {
        let mut mismatched = manually_constructed(VK_FORMAT_R8G8B8A8_UNORM);
        mismatched.mip_levels = 2;
        assert!(matches!(
            texture_data_from_ktx2(&mismatched),
            Err(TextureDataError::MipCountMismatch { .. })
        ));

        let mut overflowing_range = manually_constructed(VK_FORMAT_R8G8B8A8_UNORM);
        overflowing_range.mip_data[0].offset = u64::MAX;
        overflowing_range.mip_data[0].length = 16;
        assert!(matches!(
            texture_data_from_ktx2(&overflowing_range),
            Err(TextureDataError::MipRangeOverflow { .. })
        ));

        let mut out_of_range = manually_constructed(VK_FORMAT_R8G8B8A8_UNORM);
        out_of_range.mip_data[0].offset = 12;
        assert!(matches!(
            texture_data_from_ktx2(&out_of_range),
            Err(TextureDataError::MipOutOfRange { .. })
        ));
    }
}
