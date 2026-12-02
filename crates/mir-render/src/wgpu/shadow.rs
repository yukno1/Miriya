//! M5 批次 F：CSM 常驻阴影资源（wgpu 路径）。
//!
//! 4 张固定 1024² Depth32Float 阴影图不随交换链重建；主 PBR 的 set 4 绑定
//! ShadowUbo + 4 张深度图 + comparison sampler。阴影 pass 的 set 0 只绑定
//! 同一个 UBO，避免把当前 depth attachment 同时作为采样纹理绑定。

use wgpu::{
    AddressMode, BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindingResource,
    Buffer, BufferDescriptor, BufferUsages, CompareFunction, Device, Extent3d, FilterMode,
    MipmapFilterMode, Sampler, SamplerDescriptor, Texture, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages, TextureView, TextureViewDescriptor,
};

use crate::frame::{SHADOW_CASCADE_COUNT, SHADOW_MAP_SIZE, SHADOW_UBO_SIZE};

use super::WgpuCore;

/// 常驻 CSM 资源与 PBR set 4 bind group。
// Texture 本体由对应 view 持有所有权；保留字段便于生命周期与字节统计。
#[allow(dead_code)]
pub(crate) struct ShadowResources {
    pub(crate) textures: Vec<Texture>,
    pub(crate) views: Vec<TextureView>,
    pub(crate) sampler: Sampler,
    pub(crate) ubo: Buffer,
    /// 阴影 pass set 0（仅 ShadowUbo），供 depth-only 管线使用。
    pub(crate) view_bind_group: BindGroup,
    /// 主 PBR set 4（ShadowUbo + 4 张深度图 + comparison sampler）。
    pub(crate) bind_group: BindGroup,
    pub(crate) bytes: u64,
}

fn create_bind_group(
    device: &Device,
    layout: &BindGroupLayout,
    ubo: &Buffer,
    views: &[TextureView],
    sampler: &Sampler,
) -> BindGroup {
    let mut entries = Vec::with_capacity(SHADOW_CASCADE_COUNT + 2);
    entries.push(BindGroupEntry {
        binding: 0,
        resource: BindingResource::Buffer(ubo.as_entire_buffer_binding()),
    });
    for (index, view) in views.iter().enumerate() {
        entries.push(BindGroupEntry {
            binding: 1 + index as u32,
            resource: BindingResource::TextureView(view),
        });
    }
    entries.push(BindGroupEntry {
        binding: 5,
        resource: BindingResource::Sampler(sampler),
    });
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("wgpu csm pbr bind group"),
        layout,
        entries: &entries,
    })
}

fn create_view_bind_group(device: &Device, layout: &BindGroupLayout, ubo: &Buffer) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("wgpu csm shadow pass bind group"),
        layout,
        entries: &[BindGroupEntry {
            binding: 0,
            resource: BindingResource::Buffer(ubo.as_entire_buffer_binding()),
        }],
    })
}

/// surface/管线重建后按新 layout 重建两个 CSM bind group。
pub(crate) fn rebuild_shadow_bind_group(core: &mut WgpuCore) -> Result<(), String> {
    let (view_bgl, sample_bgl) = {
        let pipeline = core
            .pipeline
            .as_ref()
            .ok_or_else(|| "管线尚未初始化".to_string())?;
        (
            pipeline.shadow_view_bgl.clone(),
            pipeline.shadow_sample_bgl.clone(),
        )
    };
    let resources = core
        .shadow_resources
        .as_mut()
        .ok_or_else(|| "CSM 资源尚未初始化".to_string())?;
    resources.view_bind_group = create_view_bind_group(&core.device, &view_bgl, &resources.ubo);
    resources.bind_group = create_bind_group(
        &core.device,
        &sample_bgl,
        &resources.ubo,
        &resources.views,
        &resources.sampler,
    );
    Ok(())
}

/// 创建 4 张阴影图、comparison sampler、UBO 与主 PBR/阴影 pass bind group。
pub(crate) fn init_shadow_resources(core: &mut WgpuCore) -> Result<(), String> {
    let (view_bgl, sample_bgl) = {
        let pipeline = core
            .pipeline
            .as_ref()
            .ok_or_else(|| "管线尚未初始化".to_string())?;
        (
            pipeline.shadow_view_bgl.clone(),
            pipeline.shadow_sample_bgl.clone(),
        )
    };
    let device = &core.device;

    let mut textures = Vec::with_capacity(SHADOW_CASCADE_COUNT);
    let mut views = Vec::with_capacity(SHADOW_CASCADE_COUNT);
    for _ in 0..SHADOW_CASCADE_COUNT {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("wgpu csm shadow map"),
            size: Extent3d {
                width: SHADOW_MAP_SIZE,
                height: SHADOW_MAP_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Depth32Float,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor {
            label: Some("wgpu csm shadow view"),
            ..Default::default()
        });
        textures.push(texture);
        views.push(view);
    }

    let sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("wgpu csm comparison sampler"),
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Nearest,
        address_mode_u: AddressMode::ClampToEdge,
        address_mode_v: AddressMode::ClampToEdge,
        address_mode_w: AddressMode::ClampToEdge,
        compare: Some(CompareFunction::LessEqual),
        ..Default::default()
    });
    let ubo = device.create_buffer(&BufferDescriptor {
        label: Some("wgpu csm ubo"),
        size: SHADOW_UBO_SIZE as u64,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let view_bind_group = create_view_bind_group(device, &view_bgl, &ubo);
    let bind_group = create_bind_group(device, &sample_bgl, &ubo, &views, &sampler);

    let texture_bytes =
        u64::from(SHADOW_MAP_SIZE) * u64::from(SHADOW_MAP_SIZE) * 4 * SHADOW_CASCADE_COUNT as u64;
    let bytes = texture_bytes + SHADOW_UBO_SIZE as u64;
    core.track_alloc(bytes);
    core.shadow_resources = Some(ShadowResources {
        textures,
        views,
        sampler,
        ubo,
        view_bind_group,
        bind_group,
        bytes,
    });
    Ok(())
}
