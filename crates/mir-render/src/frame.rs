//! 帧数据：渲染层的纯数据输入。
//!
//! `mir-render` 不访问 ECS/场景；应用层在 extract 阶段把世界转换成这些类型（ADR-0004）。

use mir_math::Mat4;

use crate::{MaterialHandle, MeshHandle};

/// 相机 UBO（set 0 / binding 0）：`view_proj`（64 B）+ `camera_position`
/// （std140 vec3，偏移 64，含补齐共 80 B）。两个后端共享同一字节布局。
pub(crate) const CAMERA_UBO_SIZE: u64 = 80;

/// 帧在飞行数：相机 UBO 环形缓冲的份数（两个后端共享）。
pub(crate) const MAX_FRAMES_IN_FLIGHT: usize = 2;

/// 逐实例 push constants：模型矩阵 + tint，共 80 字节（低于 128 字节下限）。
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct PushConstants {
    pub(crate) model: [f32; 16],
    pub(crate) tint: [f32; 4],
}

pub(crate) const PUSH_CONSTANT_SIZE: u32 = 80;

/// push constants 的字节视图（repr(C) 且只含 f32，无填充）。
pub(crate) fn push_constant_bytes(pc: &PushConstants) -> &[u8] {
    // SAFETY: `PushConstants` 为 repr(C) 且只含 f32，无填充，大小 80。
    unsafe {
        std::slice::from_raw_parts(
            (pc as *const PushConstants).cast::<u8>(),
            std::mem::size_of::<PushConstants>(),
        )
    }
}

/// 单帧光源上限（set 2 UBO 数组长度，两后端共享）。
pub(crate) const MAX_LIGHTS: usize = 8;
/// 单个光源在 std140 中的步长：type/pad 16 B + direction 16 B + position 16 B + color/intensity 16 B。
pub(crate) const LIGHT_STRIDE: usize = 64;
/// 光照 UBO 总长：`count` + 3×f32 pad + `MAX_LIGHTS × LIGHT_STRIDE`。
pub(crate) const LIGHTS_UBO_SIZE: usize = 16 + MAX_LIGHTS * LIGHT_STRIDE;

/// 光源类型（与 Slang `LightsUbo::type` 的取值一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum LightKind {
    /// 方向光：使用 `direction`（世界系，指向光源），忽略 `position`。
    Directional = 0,
    /// 点光：使用 `position`，`direction` 忽略。
    Point = 1,
}

/// 单个光源的纯数据描述（世界坐标，单位厘米，ADR-0003）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightData {
    pub kind: LightKind,
    /// 指向光源的世界系方向；方向光使用。
    pub direction: [f32; 3],
    /// 点光世界坐标。
    pub position: [f32; 3],
    /// 线性空间光色。
    pub color: [f32; 3],
    /// 光强。
    pub intensity: f32,
}

impl Default for LightData {
    /// 保持 M2 阶段 pbr.slang 中的单方向光外观。
    fn default() -> Self {
        Self {
            kind: LightKind::Directional,
            direction: [0.30, -0.40, 0.86],
            position: [0.0; 3],
            color: [3.2, 3.0, 2.8],
            intensity: 1.0,
        }
    }
}

/// 把本帧光照写入 set 2 UBO 的 std140 字节布局。
///
/// 布局：`count:u32 @0` + pad @4..16；每光源 `type:u32 @base+0` + pad @base+4..16、
/// `direction:vec3 @base+16`、`position:vec3 @base+32`、`color:vec3 @base+48`、
/// `intensity:f32 @base+60`。超出 [`MAX_LIGHTS`] 的光源被静默截断。
pub(crate) fn lights_ubo_bytes(lights: &[LightData]) -> [u8; LIGHTS_UBO_SIZE] {
    fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_ne_bytes());
    }
    fn write_f32(bytes: &mut [u8], offset: usize, value: f32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_ne_bytes());
    }
    fn write_vec3(bytes: &mut [u8], offset: usize, value: [f32; 3]) {
        for (axis, component) in value.into_iter().enumerate() {
            write_f32(bytes, offset + axis * 4, component);
        }
    }

    let mut bytes = [0_u8; LIGHTS_UBO_SIZE];
    write_u32(&mut bytes, 0, lights.len().min(MAX_LIGHTS) as u32);
    for (slot, light) in lights.iter().take(MAX_LIGHTS).enumerate() {
        let base = 16 + slot * LIGHT_STRIDE;
        write_u32(&mut bytes, base, light.kind as u32);
        write_vec3(&mut bytes, base + 16, light.direction);
        write_vec3(&mut bytes, base + 32, light.position);
        write_vec3(&mut bytes, base + 48, light.color);
        write_f32(&mut bytes, base + 60, light.intensity);
    }
    bytes
}

/// 级联阴影数量（M5 批次 F，两后端共享的纯数据契约）。
pub const SHADOW_CASCADE_COUNT: usize = 4;
/// 级联阴影图边长（wgpu 路径固定尺寸，不随交换链重建）。
pub const SHADOW_MAP_SIZE: u32 = 1024;
/// 单个级联在 std140 UBO 中的步长：mat4（64 B）。
pub(crate) const SHADOW_MATRIX_STRIDE: usize = 64;
/// 阴影 UBO 总长：4 × mat4（256 B）+ split_far[4]（16 B）+ params（16 B）。
pub(crate) const SHADOW_UBO_SIZE: usize = 256 + 16 + 16;

/// 单个级联的纯数据描述：光源空间 view-projection + 该级覆盖的视空间远端距离。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowCascadeData {
    pub light_view_proj: Mat4,
    /// 视空间距离，单位厘米（ADR-0003）。
    pub split_far: f32,
}

/// 本帧级联阴影数据（M5 批次 F）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowData {
    pub enabled: bool,
    pub cascades: [ShadowCascadeData; SHADOW_CASCADE_COUNT],
    /// 深度偏置（光源空间 NDC）。
    pub bias: f32,
    /// 沿法线方向的世界空间偏置，单位厘米。
    pub normal_bias: f32,
}

impl Default for ShadowData {
    fn default() -> Self {
        Self {
            enabled: false,
            cascades: std::array::from_fn(|_| ShadowCascadeData {
                light_view_proj: Mat4::IDENTITY,
                split_far: 0.0,
            }),
            bias: 0.00002,
            normal_bias: 1.0,
        }
    }
}

/// 把本帧阴影数据写入 set 4 UBO 的 std140 字节布局。
///
/// 布局：`light_view_proj[4]` @0..256、`split_far[4]` @256..272、
/// `params` @272..288（enabled / bias / normal_bias / shadow texel）。
pub(crate) fn shadow_ubo_bytes(data: &ShadowData) -> [u8; SHADOW_UBO_SIZE] {
    fn write_f32(bytes: &mut [u8; SHADOW_UBO_SIZE], offset: usize, value: f32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_ne_bytes());
    }

    let mut bytes = [0_u8; SHADOW_UBO_SIZE];
    for (slot, cascade) in data.cascades.iter().enumerate() {
        let base = slot * SHADOW_MATRIX_STRIDE;
        for (index, value) in cascade
            .light_view_proj
            .to_cols_array()
            .into_iter()
            .enumerate()
        {
            write_f32(&mut bytes, base + index * 4, value);
        }
        write_f32(&mut bytes, 256 + slot * 4, cascade.split_far);
    }
    write_f32(&mut bytes, 272, if data.enabled { 1.0 } else { 0.0 });
    write_f32(&mut bytes, 276, data.bias);
    write_f32(&mut bytes, 280, data.normal_bias);
    write_f32(&mut bytes, 284, 1.0 / SHADOW_MAP_SIZE as f32);
    bytes
}

/// 后处理 UBO（M5 批次 D）：`view_proj` 64 B + `inv_view_proj` 64 B +
/// `screen_params` 16 B + `ao_params` 16 B，共 160 B。
/// 每个后处理 pass 单独写一份，`screen_params.zw` 为该 pass 的输入 texel。
pub(crate) const POST_UBO_SIZE: u64 = 160;

/// 生成后处理 UBO 字节；宽高来自当前 pass 的输入纹理尺寸。
pub(crate) fn post_ubo_bytes(
    view_proj: Mat4,
    width: u32,
    height: u32,
    extract_bloom: bool,
) -> [u8; POST_UBO_SIZE as usize] {
    fn write_f32(bytes: &mut [u8], offset: usize, value: f32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_ne_bytes());
    }
    fn write_mat4(bytes: &mut [u8], offset: usize, values: [f32; 16]) {
        for (index, value) in values.into_iter().enumerate() {
            write_f32(bytes, offset + index * 4, value);
        }
    }

    let width = width.max(1);
    let height = height.max(1);
    let mut bytes = [0_u8; POST_UBO_SIZE as usize];
    write_mat4(&mut bytes, 0, view_proj.to_cols_array());
    write_mat4(&mut bytes, 64, view_proj.inverse().to_cols_array());
    write_f32(&mut bytes, 128, width as f32);
    write_f32(&mut bytes, 132, height as f32);
    write_f32(&mut bytes, 136, 1.0 / width as f32);
    write_f32(&mut bytes, 140, 1.0 / height as f32);
    // 半径按源纹理像素；深度偏置按厘米，强度略高于 1 让接触阴影可辨。
    // ao_params.w 复用为 Bloom 首级亮度提取标志（1 = 阈值化，0 = 直接下采样）。
    write_f32(&mut bytes, 144, 4.0);
    write_f32(&mut bytes, 148, 1.0);
    write_f32(&mut bytes, 152, 1.2);
    write_f32(&mut bytes, 156, if extract_bloom { 1.0 } else { 0.0 });
    bytes
}

/// 相机帧数据。
///
/// R-12 起 PBR 高光需要相机世界位置（视线方向 `V = normalize(camera_position - world_pos)`）；
/// UBO 布局为 std140：`view_proj`（64 B）+ `camera_position`（偏移 64，补齐到 80 B）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraFrame {
    pub view_proj: Mat4,
    /// 相机世界坐标，单位厘米（ADR-0003；渲染层只做纯数据传递）。
    pub camera_position: [f32; 3],
}

impl Default for CameraFrame {
    fn default() -> Self {
        Self {
            view_proj: Mat4::IDENTITY,
            camera_position: [0.0; 3],
        }
    }
}

/// 单个实例：模型矩阵 + 颜色 tint。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InstanceData {
    pub model: Mat4,
    pub tint: [f32; 4],
}

impl Default for InstanceData {
    fn default() -> Self {
        Self {
            model: Mat4::IDENTITY,
            tint: [1.0, 1.0, 1.0, 1.0],
        }
    }
}

/// 一帧内的一次绘制请求（网格 + 实例数据 + 可选材质）。
///
/// `material = None` 表示使用渲染层内置的默认材质（白色 Lambert）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DrawInstance {
    pub mesh: MeshHandle,
    pub material: Option<MaterialHandle>,
    pub data: InstanceData,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_gpu_layouts_are_stable() {
        assert_eq!(CAMERA_UBO_SIZE, 80);
        assert_eq!(MAX_FRAMES_IN_FLIGHT, 2);
        assert_eq!(
            std::mem::size_of::<PushConstants>(),
            PUSH_CONSTANT_SIZE as usize
        );
        assert_eq!(std::mem::align_of::<PushConstants>(), 4);
    }

    #[test]
    fn defaults_are_identity_and_white() {
        let camera = CameraFrame::default();
        assert_eq!(camera.view_proj, Mat4::IDENTITY);

        let instance = InstanceData::default();
        assert_eq!(instance.model, Mat4::IDENTITY);
        assert_eq!(instance.tint, [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn lights_ubo_layout_matches_std140() {
        assert_eq!(LIGHT_STRIDE, 64);
        assert_eq!(LIGHTS_UBO_SIZE, 528);
        let light = LightData {
            kind: LightKind::Point,
            position: [10.0, 20.0, 30.0],
            intensity: 2.5,
            ..LightData::default()
        };
        let bytes = lights_ubo_bytes(&[light]);
        assert_eq!(u32::from_ne_bytes(bytes[0..4].try_into().unwrap()), 1);
        assert_eq!(
            f32::from_ne_bytes(bytes[36..40].try_into().unwrap()),
            light.direction[1]
        );
        assert_eq!(
            f32::from_ne_bytes(bytes[48..52].try_into().unwrap()),
            light.position[0]
        );
        assert_eq!(
            f32::from_ne_bytes(bytes[76..80].try_into().unwrap()),
            light.intensity
        );
        assert_eq!(bytes[16 + LIGHT_STRIDE], 0, "第二槽位应为空");
    }

    #[test]
    fn post_ubo_layout_matches_std140() {
        assert_eq!(POST_UBO_SIZE, 160);
        let bytes = post_ubo_bytes(Mat4::IDENTITY, 1920, 1080, false);
        assert_eq!(f32::from_ne_bytes(bytes[0..4].try_into().unwrap()), 1.0);
        assert_eq!(f32::from_ne_bytes(bytes[64..68].try_into().unwrap()), 1.0);
        assert_eq!(
            f32::from_ne_bytes(bytes[128..132].try_into().unwrap()),
            1920.0
        );
        assert_eq!(
            f32::from_ne_bytes(bytes[132..136].try_into().unwrap()),
            1080.0
        );
        assert_eq!(f32::from_ne_bytes(bytes[144..148].try_into().unwrap()), 4.0);
        assert_eq!(f32::from_ne_bytes(bytes[156..160].try_into().unwrap()), 0.0);
        let extract = post_ubo_bytes(Mat4::IDENTITY, 1920, 1080, true);
        assert_eq!(
            f32::from_ne_bytes(extract[156..160].try_into().unwrap()),
            1.0
        );
    }

    #[test]
    fn lights_ubo_truncates_to_max_lights() {
        let lights = vec![LightData::default(); MAX_LIGHTS + 3];
        let bytes = lights_ubo_bytes(&lights);
        assert_eq!(u32::from_ne_bytes(bytes[0..4].try_into().unwrap()), 8);
    }

    #[test]
    fn shadow_ubo_layout_matches_std140() {
        assert_eq!(SHADOW_CASCADE_COUNT, 4);
        assert_eq!(SHADOW_UBO_SIZE, 288);
        let mut data = ShadowData {
            enabled: true,
            bias: 0.25,
            normal_bias: 4.0,
            ..ShadowData::default()
        };
        data.cascades[1].split_far = 1234.0;
        data.cascades[2].light_view_proj =
            Mat4::from_translation(mir_math::Vec3::new(8.0, 0.0, 0.0));
        let bytes = shadow_ubo_bytes(&data);
        assert_eq!(f32::from_ne_bytes(bytes[272..276].try_into().unwrap()), 1.0);
        assert_eq!(
            f32::from_ne_bytes(bytes[276..280].try_into().unwrap()),
            0.25
        );
        assert_eq!(f32::from_ne_bytes(bytes[280..284].try_into().unwrap()), 4.0);
        assert_eq!(
            f32::from_ne_bytes(bytes[256 + 4..256 + 8].try_into().unwrap()),
            1234.0
        );
        assert_eq!(
            f32::from_ne_bytes(
                bytes[2 * SHADOW_MATRIX_STRIDE + 12 * 4..2 * SHADOW_MATRIX_STRIDE + 13 * 4]
                    .try_into()
                    .unwrap(),
            ),
            8.0
        );
        assert!(
            (f32::from_ne_bytes(bytes[284..288].try_into().unwrap()) - 1.0 / 1024.0).abs() < 1e-9
        );
    }
}
