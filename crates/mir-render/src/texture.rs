//! 纹理纯数据与句柄（M5 批次 A，R-01）。
//!
//! 渲染层只接受纯数据（ADR-0012）：`ImageData`（RGBA8 单 mip）走 `from_rgba8`，
//! `Ktx2Data`（多 mip，含层级元数据）由 `mir-asset::texture_data_from_ktx2` 转换后
//! 调用 `RenderContext::create_texture`；GPU 上传细节见 `vulkan::texture`。
//!
//! [`ImageFormat`] 是全 crate 唯一的图像格式来源（RenderGraph transient 声明
//! 与纹理上传共用，避免双枚举漂移）。

use std::fmt;

use thiserror::Error;

/// 纹理槽位上限（两后端共享）。
pub(crate) const MAX_TEXTURES: usize = 128;

/// 图像格式（纯数据枚举，覆盖 M5 实际用到的未压缩格式）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    /// 8 位 RGBA，线性空间（贴图默认）。
    R8G8B8A8Unorm,
    /// 8 位 RGBA，sRGB 传输函数（albedo 常用）。
    R8G8B8A8Srgb,
    /// 11-11-10 位打包浮点（HDR 渲染目标常用）。
    B10G11R11Ufloat,
    /// 16 位 RGBA 浮点（HDR 渲染目标）。
    R16G16B16A16Sfloat,
    /// 32 位单通道浮点。
    R32Sfloat,
    /// 32 位深度。
    D32Sfloat,
}

impl fmt::Display for ImageFormat {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::R8G8B8A8Unorm => "R8G8B8A8_UNORM",
            Self::R8G8B8A8Srgb => "R8G8B8A8_SRGB",
            Self::B10G11R11Ufloat => "B10G11R11_UFLOAT_PACK32",
            Self::R16G16B16A16Sfloat => "R16G16B16A16_SFLOAT",
            Self::R32Sfloat => "R32_SFLOAT",
            Self::D32Sfloat => "D32_SFLOAT",
        };
        formatter.write_str(name)
    }
}

impl ImageFormat {
    /// 每个 texel 的字节数（上述格式均无块压缩，texel 尺寸固定）。
    pub fn bytes_per_texel(self) -> usize {
        match self {
            Self::R8G8B8A8Unorm | Self::R8G8B8A8Srgb => 4,
            Self::B10G11R11Ufloat => 4,
            Self::R16G16B16A16Sfloat => 8,
            Self::R32Sfloat => 4,
            Self::D32Sfloat => 4,
        }
    }
}

/// 单个 mip 层在 [`TextureData::bytes`] 内的字节范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MipRange {
    pub offset: usize,
    pub length: usize,
}

/// 纹理纯数据：格式 + 尺寸 + mip 链字节缓冲。
///
/// 构造时校验 mip 布局（层级尺寸按 `max(1, dim >> i)` 推导），避免越界 copy
/// 在 GPU 路径上触发校验层 VUID。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureData {
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    /// mip 层范围，`mip_data[i]` 对应 mip level `i`（长度 == mip 层数）。
    pub mip_data: Vec<MipRange>,
    pub bytes: Vec<u8>,
}

/// 纹理数据校验错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum TextureDataError {
    #[error("纹理尺寸非法：{width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("mip 层数 {count} 超过该尺寸上限 {max}")]
    TooManyMips { count: usize, max: usize },
    #[error("mip {level} 字节数不匹配：期望 {expected}，实际 {actual}")]
    MipSizeMismatch {
        level: usize,
        expected: usize,
        actual: usize,
    },
    #[error("mip {level} 数据范围 [{offset}, {end}) 越界（总长 {total}）")]
    MipOutOfRange {
        level: usize,
        offset: usize,
        end: usize,
        total: usize,
    },
    #[error("mip {level} 尺寸 {width}x{height} 按像素字节数计算溢出")]
    SizeOverflow {
        level: usize,
        width: u32,
        height: u32,
    },
    #[error("mip {level} 数据范围 offset {offset} + length {length} 溢出")]
    MipRangeOverflow {
        level: usize,
        offset: usize,
        length: usize,
    },
    #[error("不支持的纹理格式：{0}")]
    UnsupportedFormat(u32),
    #[error(
        "不支持的纹理布局：array_layers {array_layers}、face_count {face_count}（仅支持 2D 单图）"
    )]
    UnsupportedTextureLayout { array_layers: u32, face_count: u32 },
    #[error("KTX2 声明的 mip 层数 {declared} 与实际范围数 {actual} 不一致")]
    MipCountMismatch { declared: u32, actual: usize },
    #[error("mip {level} 范围无法转换到当前平台：offset {offset}、length {length}")]
    MipRangeError {
        level: usize,
        offset: u64,
        length: u64,
    },
}

impl TextureData {
    /// 构造并校验纹理数据。
    pub fn new(
        format: ImageFormat,
        width: u32,
        height: u32,
        mip_data: Vec<MipRange>,
        bytes: Vec<u8>,
    ) -> Result<Self, TextureDataError> {
        Self::validate(format, width, height, &mip_data, bytes.len())?;
        Ok(Self {
            format,
            width,
            height,
            mip_data,
            bytes,
        })
    }

    /// 消费端复校验：字段为 `pub`，直接构造可绕过 [`TextureData::new`]，
    /// GPU 上传前必须再验一次（与 `MeshData::is_valid` 口径一致）。
    pub fn is_valid(&self) -> bool {
        Self::validate(
            self.format,
            self.width,
            self.height,
            &self.mip_data,
            self.bytes.len(),
        )
        .is_ok()
    }

    fn validate(
        format: ImageFormat,
        width: u32,
        height: u32,
        mip_data: &[MipRange],
        bytes_len: usize,
    ) -> Result<(), TextureDataError> {
        if width == 0 || height == 0 {
            return Err(TextureDataError::InvalidDimensions { width, height });
        }
        let max_mips = mip_level_count(width, height);
        if mip_data.is_empty() {
            return Err(TextureDataError::TooManyMips {
                count: 0,
                max: max_mips,
            });
        }
        if mip_data.len() > max_mips {
            return Err(TextureDataError::TooManyMips {
                count: mip_data.len(),
                max: max_mips,
            });
        }
        let texel = format.bytes_per_texel();
        for (level, mip) in mip_data.iter().enumerate() {
            let level_width = mip_dimension(width, level);
            let level_height = mip_dimension(height, level);
            let expected = (level_width as usize)
                .checked_mul(level_height as usize)
                .and_then(|pixels| pixels.checked_mul(texel))
                .ok_or(TextureDataError::SizeOverflow {
                    level,
                    width: level_width,
                    height: level_height,
                })?;
            if mip.length != expected {
                return Err(TextureDataError::MipSizeMismatch {
                    level,
                    expected,
                    actual: mip.length,
                });
            }
            let end =
                mip.offset
                    .checked_add(mip.length)
                    .ok_or(TextureDataError::MipRangeOverflow {
                        level,
                        offset: mip.offset,
                        length: mip.length,
                    })?;
            if end > bytes_len {
                return Err(TextureDataError::MipOutOfRange {
                    level,
                    offset: mip.offset,
                    end,
                    total: bytes_len,
                });
            }
        }
        Ok(())
    }

    /// 单 mip RGBA8 便捷构造（PNG/`ImageData` 路径）。
    pub fn from_rgba8(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, TextureDataError> {
        let length = rgba.len();
        Self::new(
            ImageFormat::R8G8B8A8Unorm,
            width,
            height,
            vec![MipRange { offset: 0, length }],
            rgba,
        )
    }

    /// mip 层数。
    pub fn mip_levels(&self) -> u32 {
        self.mip_data.len() as u32
    }
}

/// mip level `i` 的维度：`max(1, dim >> i)`。
pub(crate) fn mip_dimension(dimension: u32, level: usize) -> u32 {
    dimension.checked_shr(level as u32).unwrap_or(0).max(1)
}

/// 给定尺寸的完整 mip 链层数：`floor(log2(max(w, h))) + 1`。
pub(crate) fn mip_level_count(width: u32, height: u32) -> usize {
    let max = width.max(height);
    32 - max.leading_zeros() as usize
}

/// 纹理句柄：不透明、可复制；内部编码槽位与世代号，销毁后旧句柄自动失效
/// （风格对齐 [`crate::MaterialHandle`] / [`crate::MeshHandle`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureHandle(u64);

impl TextureHandle {
    /// 无纹理哨兵句柄：槽位索引越界，任何槽位表查询都会返回 `None`。
    ///
    /// 材质默认用它表示「不采样贴图」，渲染层回退到内置默认纹理。
    pub const INVALID: Self = Self(u64::MAX);

    pub(crate) fn from_parts(index: u32, generation: u32) -> Self {
        Self(((generation as u64) << 32) | index as u64)
    }

    pub(crate) fn index(self) -> usize {
        (self.0 & 0xFFFF_FFFF) as usize
    }

    pub(crate) fn generation(self) -> u32 {
        (self.0 >> 32) as u32
    }
}

/// 校验 IBL 环境贴图（M5 批次 E）：单 mip RGBA16F equirect 数据。
pub(crate) fn validate_environment_data(data: &TextureData) -> Result<(), String> {
    if !data.is_valid() {
        return Err("IBL 环境贴图数据无效：mip 布局越界或尺寸不匹配".to_string());
    }
    if data.format != ImageFormat::R16G16B16A16Sfloat {
        return Err("IBL 环境贴图必须是 R16G16B16A16Sfloat".to_string());
    }
    if data.width == 0 || data.height == 0 || data.mip_data.len() != 1 {
        return Err("IBL 环境贴图需要单 mip 且尺寸非零".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_mip_rgba8_is_accepted() {
        let data = TextureData::from_rgba8(4, 4, vec![0u8; 64]).unwrap();
        assert_eq!(data.format, ImageFormat::R8G8B8A8Unorm);
        assert_eq!(data.mip_levels(), 1);
        assert_eq!(data.mip_data[0].length, 64);
    }

    #[test]
    fn mip_chain_dimensions_match_expected_sizes() {
        // 4x4 RGBA8 完整链：4x4 → 2x2 → 1x1（64 + 16 + 4 字节）。
        let bytes = vec![0u8; 64 + 16 + 4];
        let mips = vec![
            MipRange {
                offset: 0,
                length: 64,
            },
            MipRange {
                offset: 64,
                length: 16,
            },
            MipRange {
                offset: 80,
                length: 4,
            },
        ];
        let data = TextureData::new(ImageFormat::R8G8B8A8Unorm, 4, 4, mips, bytes).unwrap();
        assert_eq!(data.mip_levels(), 3);
    }

    #[test]
    fn zero_dimensions_are_rejected() {
        let err = TextureData::from_rgba8(0, 4, Vec::new()).unwrap_err();
        assert!(matches!(err, TextureDataError::InvalidDimensions { .. }));
    }

    #[test]
    fn empty_mip_list_is_rejected() {
        let err =
            TextureData::new(ImageFormat::R32Sfloat, 4, 4, Vec::new(), Vec::new()).unwrap_err();
        assert!(matches!(
            err,
            TextureDataError::TooManyMips { count: 0, .. }
        ));
    }

    #[test]
    fn mip_size_mismatch_is_rejected() {
        let err = TextureData::new(
            ImageFormat::R8G8B8A8Unorm,
            4,
            4,
            vec![MipRange {
                offset: 0,
                length: 32,
            }],
            vec![0u8; 32],
        )
        .unwrap_err();
        assert!(matches!(
            err,
            TextureDataError::MipSizeMismatch {
                level: 0,
                expected: 64,
                actual: 32
            }
        ));
    }

    #[test]
    fn mip_out_of_range_is_rejected() {
        let err = TextureData::new(
            ImageFormat::R8G8B8A8Unorm,
            4,
            4,
            vec![MipRange {
                offset: 60,
                length: 64,
            }],
            vec![0u8; 64],
        )
        .unwrap_err();
        assert!(matches!(
            err,
            TextureDataError::MipOutOfRange {
                level: 0,
                offset: 60,
                end: 124,
                total: 64
            }
        ));
    }

    #[test]
    fn too_many_mips_are_rejected() {
        // 1x1 只允许 1 层 mip。
        let err = TextureData::new(
            ImageFormat::R8G8B8A8Unorm,
            1,
            1,
            vec![
                MipRange {
                    offset: 0,
                    length: 4,
                },
                MipRange {
                    offset: 0,
                    length: 4,
                },
            ],
            vec![0u8; 4],
        )
        .unwrap_err();
        assert!(matches!(
            err,
            TextureDataError::TooManyMips { count: 2, max: 1 }
        ));
    }

    #[test]
    fn directly_constructed_invalid_texture_fails_is_valid() {
        let data = TextureData {
            format: ImageFormat::R8G8B8A8Unorm,
            width: 4,
            height: 4,
            mip_data: vec![MipRange {
                offset: usize::MAX - 3,
                length: 4,
            }],
            bytes: vec![0; 64],
        };
        assert!(!data.is_valid());
    }

    #[test]
    fn mip_range_overflow_is_an_error_not_a_panic() {
        let err = TextureData::new(
            ImageFormat::R8G8B8A8Unorm,
            4,
            4,
            vec![MipRange {
                offset: usize::MAX,
                length: 64,
            }],
            vec![0; 64],
        )
        .unwrap_err();
        assert!(matches!(err, TextureDataError::MipRangeOverflow { .. }));
    }

    #[test]
    fn huge_dimensions_report_size_overflow() {
        let err = TextureData::new(
            ImageFormat::R16G16B16A16Sfloat,
            u32::MAX,
            u32::MAX,
            vec![MipRange {
                offset: 0,
                length: usize::MAX,
            }],
            Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(err, TextureDataError::SizeOverflow { .. }));
    }

    #[test]
    fn bytes_per_texel_matches_format_width() {
        assert_eq!(ImageFormat::R8G8B8A8Unorm.bytes_per_texel(), 4);
        assert_eq!(ImageFormat::R8G8B8A8Srgb.bytes_per_texel(), 4);
        assert_eq!(ImageFormat::B10G11R11Ufloat.bytes_per_texel(), 4);
        assert_eq!(ImageFormat::R16G16B16A16Sfloat.bytes_per_texel(), 8);
        assert_eq!(ImageFormat::R32Sfloat.bytes_per_texel(), 4);
        assert_eq!(ImageFormat::D32Sfloat.bytes_per_texel(), 4);
    }

    #[test]
    fn handle_encodes_index_and_generation() {
        let handle = TextureHandle::from_parts(7, 5);
        assert_eq!(handle.index(), 7);
        assert_eq!(handle.generation(), 5);
        assert_ne!(handle, TextureHandle::from_parts(7, 6));
        assert_ne!(handle, TextureHandle::from_parts(8, 5));
    }

    #[test]
    fn invalid_handle_never_aliases_a_real_slot() {
        assert_ne!(TextureHandle::INVALID, TextureHandle::from_parts(0, 0));
        assert_ne!(
            TextureHandle::INVALID,
            TextureHandle::from_parts(u32::MAX, u32::MAX - 1)
        );
        let mut table = crate::resource_table::SlotTable::new();
        let (index, generation) = table.insert(1_u8);
        assert!(table.get(index, generation).is_some());
        assert!(
            table
                .get(
                    TextureHandle::INVALID.index(),
                    TextureHandle::INVALID.generation()
                )
                .is_none()
        );
    }

    #[test]
    fn mip_helpers_match_full_chain() {
        assert_eq!(mip_level_count(1920, 1080), 11);
        assert_eq!(mip_level_count(1, 1), 1);
        assert_eq!(mip_dimension(1080, 1), 540);
        assert_eq!(mip_dimension(1080, 20), 1);
    }

    #[test]
    fn environment_data_requires_rgba16f_single_mip() {
        let rgba8 = TextureData::from_rgba8(1, 1, vec![0; 4]).unwrap();
        assert!(validate_environment_data(&rgba8).is_err());
        let hdr = TextureData::new(
            ImageFormat::R16G16B16A16Sfloat,
            1,
            1,
            vec![MipRange {
                offset: 0,
                length: 8,
            }],
            vec![0; 8],
        )
        .unwrap();
        assert!(validate_environment_data(&hdr).is_ok());
    }
}
