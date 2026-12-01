//! M5 批次 E：equirect HDR 的 IBL 一次性预计算（wgpu 路径）。
//!
//! 启动时把 HDR 纹理转成 cubemap，再卷积出 irradiance / prefiltered 与 BRDF LUT；
//! 产物常驻显存，不进入每帧 RenderGraph（ADR-0014：wgpu 不翻译 barrier）。

use std::num::NonZeroU64;

use wgpu::util::DeviceExt;
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingResource, BindingType, BlendState, Buffer, BufferBinding,
    BufferBindingType, BufferDescriptor, BufferUsages, Color, CommandEncoderDescriptor, Device,
    Extent3d, FilterMode, LoadOp, MipmapFilterMode, Operations, PipelineLayout,
    PipelineLayoutDescriptor, Queue, RenderPassColorAttachment, RenderPassDescriptor, Sampler,
    SamplerBindingType, SamplerDescriptor, ShaderModule, ShaderStages, StoreOp, Texture,
    TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType, TextureUsages,
    TextureView, TextureViewDescriptor, TextureViewDimension,
};

use crate::texture::{ImageFormat, TextureData};

use super::WgpuCore;

const ENV_CUBE_SIZE: u32 = 64;
const IRRADIANCE_CUBE_SIZE: u32 = 32;
const PREFILTER_CUBE_SIZE: u32 = 128;
const PREFILTER_MIPS: u32 = 5;
const BRDF_LUT_SIZE: u32 = 512;
/// 动态 UBO 槽位按 256 B 对齐。
const UBO_STRIDE: u64 = 256;
const UBO_SIZE: u64 = 16;
const ENV_PASS_COUNT: usize = 6;
const IRRADIANCE_PASS_COUNT: usize = 6;
const PREFILTER_PASS_COUNT: usize = 6 * PREFILTER_MIPS as usize;
const BRDF_SLOT: usize = ENV_PASS_COUNT + IRRADIANCE_PASS_COUNT + PREFILTER_PASS_COUNT;
const TOTAL_PASS_COUNT: usize = BRDF_SLOT + 1;

/// 常驻 IBL 资源与 PBR set 3 bind group。
// Texture 本体由对应 view 持有所有权；保留字段便于生命周期与统计（同 PostTargets）。
#[allow(dead_code)]
pub(crate) struct IblResources {
    irradiance_texture: Texture,
    irradiance_cube_view: TextureView,
    prefiltered_texture: Texture,
    prefiltered_cube_view: TextureView,
    brdf_texture: Texture,
    brdf_view: TextureView,
    sampler: Sampler,
    params: Buffer,
    pub(crate) bind_group: BindGroup,
    pub(crate) bytes: u64,
}

fn cube_bytes(size: u32, mips: u32) -> u64 {
    let mut total = 0;
    let mut dimension = size;
    for _ in 0..mips {
        total += 6 * u64::from(dimension) * u64::from(dimension) * 8;
        dimension = (dimension / 2).max(1);
    }
    total
}

fn create_cube(device: &Device, size: u32, mips: u32, label: &'static str) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 6,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba16Float,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

fn cube_view(texture: &Texture, label: &'static str) -> TextureView {
    texture.create_view(&TextureViewDescriptor {
        label: Some(label),
        dimension: Some(TextureViewDimension::Cube),
        ..Default::default()
    })
}

fn face_view(texture: &Texture, face: u32, mip: u32) -> TextureView {
    texture.create_view(&TextureViewDescriptor {
        label: Some("wgpu ibl face view"),
        dimension: Some(TextureViewDimension::D2),
        base_mip_level: mip,
        mip_level_count: Some(1),
        base_array_layer: face,
        array_layer_count: Some(1),
        ..Default::default()
    })
}

fn create_sampler(device: &Device) -> Sampler {
    device.create_sampler(&SamplerDescriptor {
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Linear,
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        ..Default::default()
    })
}

fn params_bytes(values: [f32; 4]) -> [u8; UBO_SIZE as usize] {
    let mut bytes = [0_u8; UBO_SIZE as usize];
    for (index, value) in values.into_iter().enumerate() {
        bytes[index * 4..index * 4 + 4].copy_from_slice(&value.to_ne_bytes());
    }
    bytes
}

fn write_params(queue: &Queue, buffer: &Buffer, slot: usize, values: [f32; 4]) {
    let bytes = params_bytes(values);
    queue.write_buffer(buffer, (slot as u64) * UBO_STRIDE, &bytes);
}

fn dynamic_bgl(
    device: &Device,
    texture_dimension: Option<TextureViewDimension>,
) -> BindGroupLayout {
    let mut entries = vec![BindGroupLayoutEntry {
        binding: 0,
        visibility: ShaderStages::FRAGMENT,
        ty: BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: NonZeroU64::new(UBO_SIZE),
        },
        count: None,
    }];
    if let Some(dimension) = texture_dimension {
        entries.push(BindGroupLayoutEntry {
            binding: 1,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: true },
                view_dimension: dimension,
                multisampled: false,
            },
            count: None,
        });
        entries.push(BindGroupLayoutEntry {
            binding: 2,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Sampler(SamplerBindingType::Filtering),
            count: None,
        });
    }
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("wgpu ibl precompute bgl"),
        entries: &entries,
    })
}

fn fullscreen_pipeline(
    core: &WgpuCore,
    module: &ShaderModule,
    layout: &PipelineLayout,
    label: &'static str,
) -> wgpu::RenderPipeline {
    core.create_fullscreen_pipeline(
        module,
        layout,
        TextureFormat::Rgba16Float,
        label,
        None::<BlendState>,
    )
}

/// 无 HDR 资产时的占位资源：enabled=0，PBR 回退到原半球环境项。
pub(crate) fn create_default_ibl(core: &mut WgpuCore) -> Result<(), String> {
    let bgl = core
        .pipeline
        .as_ref()
        .ok_or_else(|| "管线尚未初始化".to_string())?
        .ibl_bgl
        .clone();
    let irradiance_texture = create_cube(&core.device, 1, 1, "wgpu ibl fallback irradiance");
    let prefiltered_texture = create_cube(&core.device, 1, 1, "wgpu ibl fallback prefiltered");
    let brdf_texture = core.device.create_texture(&TextureDescriptor {
        label: Some("wgpu ibl fallback brdf"),
        size: Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba16Float,
        usage: TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let irradiance_cube_view = cube_view(&irradiance_texture, "wgpu ibl fallback irradiance cube");
    let prefiltered_cube_view =
        cube_view(&prefiltered_texture, "wgpu ibl fallback prefiltered cube");
    let brdf_view = brdf_texture.create_view(&TextureViewDescriptor::default());
    let sampler = create_sampler(&core.device);
    let params = core
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("wgpu ibl params"),
            contents: &params_bytes([0.0, 1.0, (PREFILTER_MIPS - 1) as f32, 0.0]),
            usage: BufferUsages::UNIFORM,
        });
    let bind_group = core.device.create_bind_group(&BindGroupDescriptor {
        label: Some("wgpu ibl bind group"),
        layout: &bgl,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(&irradiance_cube_view),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::TextureView(&prefiltered_cube_view),
            },
            BindGroupEntry {
                binding: 2,
                resource: BindingResource::TextureView(&brdf_view),
            },
            BindGroupEntry {
                binding: 3,
                resource: BindingResource::Sampler(&sampler),
            },
            BindGroupEntry {
                binding: 4,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &params,
                    offset: 0,
                    size: NonZeroU64::new(UBO_SIZE),
                }),
            },
        ],
    });
    let bytes = cube_bytes(1, 1) * 2 + 8 + UBO_SIZE;
    core.track_alloc(bytes);
    core.ibl_resources = Some(IblResources {
        irradiance_texture,
        irradiance_cube_view,
        prefiltered_texture,
        prefiltered_cube_view,
        brdf_texture,
        brdf_view,
        sampler,
        params,
        bind_group,
        bytes,
    });
    Ok(())
}

/// pipeline 因 surface 格式重建后，用当前 BGL 重建 PBR 的 set 3 bind group。
pub(crate) fn rebuild_ibl_bind_group(core: &mut WgpuCore) -> Result<(), String> {
    let Some(resources) = core.ibl_resources.as_mut() else {
        return Ok(());
    };
    let bgl = core
        .pipeline
        .as_ref()
        .ok_or_else(|| "管线尚未初始化".to_string())?
        .ibl_bgl
        .clone();
    resources.bind_group = core.device.create_bind_group(&BindGroupDescriptor {
        label: Some("wgpu ibl bind group"),
        layout: &bgl,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(&resources.irradiance_cube_view),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::TextureView(&resources.prefiltered_cube_view),
            },
            BindGroupEntry {
                binding: 2,
                resource: BindingResource::TextureView(&resources.brdf_view),
            },
            BindGroupEntry {
                binding: 3,
                resource: BindingResource::Sampler(&resources.sampler),
            },
            BindGroupEntry {
                binding: 4,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &resources.params,
                    offset: 0,
                    size: NonZeroU64::new(UBO_SIZE),
                }),
            },
        ],
    });
    Ok(())
}

/// 设置环境贴图：预计算完成后替换常驻资源；失败时保留原环境。
pub(crate) fn set_environment(core: &mut WgpuCore, data: &TextureData) -> Result<(), String> {
    if data.format != ImageFormat::R16G16B16A16Sfloat {
        return Err("IBL 环境贴图必须是 R16G16B16A16Sfloat".to_string());
    }
    if data.width == 0 || data.height == 0 || data.mip_data.len() != 1 {
        return Err("IBL 环境贴图需要单 mip 且尺寸非零".to_string());
    }
    let resources = precompute(core, data)?;
    if let Some(old) = core.ibl_resources.replace(resources) {
        core.track_free(old.bytes);
    }
    Ok(())
}

fn precompute(core: &mut WgpuCore, data: &TextureData) -> Result<IblResources, String> {
    let bgl = core
        .pipeline
        .as_ref()
        .ok_or_else(|| "管线尚未初始化".to_string())?
        .ibl_bgl
        .clone();
    let vbo = core
        .pipeline
        .as_ref()
        .ok_or_else(|| "管线尚未初始化".to_string())?
        .fullscreen_vbo
        .clone();

    let source = core.device.create_texture(&TextureDescriptor {
        label: Some("wgpu ibl equirect"),
        size: Extent3d {
            width: data.width,
            height: data.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba16Float,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    core.queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &source,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &data.bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(data.width * data.format.bytes_per_texel() as u32),
            rows_per_image: Some(data.height),
        },
        Extent3d {
            width: data.width,
            height: data.height,
            depth_or_array_layers: 1,
        },
    );
    let source_view = source.create_view(&TextureViewDescriptor::default());
    let source_sampler = create_sampler(&core.device);

    let env_cube = create_cube(&core.device, ENV_CUBE_SIZE, 1, "wgpu ibl environment cube");
    let irradiance_texture =
        create_cube(&core.device, IRRADIANCE_CUBE_SIZE, 1, "wgpu ibl irradiance");
    let prefiltered_texture = create_cube(
        &core.device,
        PREFILTER_CUBE_SIZE,
        PREFILTER_MIPS,
        "wgpu ibl prefiltered",
    );
    let brdf_texture = core.device.create_texture(&TextureDescriptor {
        label: Some("wgpu ibl brdf lut"),
        size: Extent3d {
            width: BRDF_LUT_SIZE,
            height: BRDF_LUT_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba16Float,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });

    let ubo = core.device.create_buffer(&BufferDescriptor {
        label: Some("wgpu ibl precompute params"),
        size: UBO_STRIDE * TOTAL_PASS_COUNT as u64,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    for face in 0..6 {
        write_params(
            &core.queue,
            &ubo,
            face,
            [face as f32, 0.0, ENV_CUBE_SIZE as f32, 0.0],
        );
        write_params(
            &core.queue,
            &ubo,
            ENV_PASS_COUNT + face,
            [face as f32, 0.0, IRRADIANCE_CUBE_SIZE as f32, 0.0],
        );
        for mip in 0..PREFILTER_MIPS as usize {
            write_params(
                &core.queue,
                &ubo,
                ENV_PASS_COUNT + IRRADIANCE_PASS_COUNT + mip * 6 + face,
                [
                    face as f32,
                    mip as f32,
                    (PREFILTER_MIPS - 1) as f32,
                    ENV_CUBE_SIZE as f32,
                ],
            );
        }
    }
    write_params(&core.queue, &ubo, BRDF_SLOT, [0.0; 4]);

    let env_bgl = dynamic_bgl(&core.device, Some(TextureViewDimension::D2));
    let cube_bgl = dynamic_bgl(&core.device, Some(TextureViewDimension::Cube));
    let brdf_bgl = dynamic_bgl(&core.device, None);
    let env_bind_group = core.device.create_bind_group(&BindGroupDescriptor {
        label: Some("wgpu ibl env bind group"),
        layout: &env_bgl,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &ubo,
                    offset: 0,
                    size: NonZeroU64::new(UBO_SIZE),
                }),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::TextureView(&source_view),
            },
            BindGroupEntry {
                binding: 2,
                resource: BindingResource::Sampler(&source_sampler),
            },
        ],
    });
    let env_cube_view = cube_view(&env_cube, "wgpu ibl converted cube");
    let cube_bind_group = core.device.create_bind_group(&BindGroupDescriptor {
        label: Some("wgpu ibl cube bind group"),
        layout: &cube_bgl,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &ubo,
                    offset: 0,
                    size: NonZeroU64::new(UBO_SIZE),
                }),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::TextureView(&env_cube_view),
            },
            BindGroupEntry {
                binding: 2,
                resource: BindingResource::Sampler(&source_sampler),
            },
        ],
    });
    let brdf_bind_group = core.device.create_bind_group(&BindGroupDescriptor {
        label: Some("wgpu ibl brdf bind group"),
        layout: &brdf_bgl,
        entries: &[BindGroupEntry {
            binding: 0,
            resource: BindingResource::Buffer(BufferBinding {
                buffer: &ubo,
                offset: 0,
                size: NonZeroU64::new(UBO_SIZE),
            }),
        }],
    });

    let env_layout = core
        .device
        .create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("wgpu ibl env layout"),
            bind_group_layouts: &[Some(&env_bgl)],
            immediate_size: 0,
        });
    let cube_layout = core
        .device
        .create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("wgpu ibl cube layout"),
            bind_group_layouts: &[Some(&cube_bgl)],
            immediate_size: 0,
        });
    let brdf_layout = core
        .device
        .create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("wgpu ibl brdf layout"),
            bind_group_layouts: &[Some(&brdf_bgl)],
            immediate_size: 0,
        });
    let env_module = core.device.create_shader_module(wgpu::include_spirv!(
        "../../../../shaders/ibl/env_convert.spv"
    ));
    let irradiance_module = core.device.create_shader_module(wgpu::include_spirv!(
        "../../../../shaders/ibl/irradiance.spv"
    ));
    let prefilter_module = core.device.create_shader_module(wgpu::include_spirv!(
        "../../../../shaders/ibl/prefilter.spv"
    ));
    let brdf_module = core
        .device
        .create_shader_module(wgpu::include_spirv!("../../../../shaders/ibl/brdf.spv"));
    let env_pipeline = fullscreen_pipeline(core, &env_module, &env_layout, "wgpu ibl env convert");
    let irradiance_pipeline = fullscreen_pipeline(
        core,
        &irradiance_module,
        &cube_layout,
        "wgpu ibl irradiance",
    );
    let prefilter_pipeline =
        fullscreen_pipeline(core, &prefilter_module, &cube_layout, "wgpu ibl prefilter");
    let brdf_pipeline = fullscreen_pipeline(core, &brdf_module, &brdf_layout, "wgpu ibl brdf");

    let mut encoder = core
        .device
        .create_command_encoder(&CommandEncoderDescriptor {
            label: Some("wgpu ibl precompute encoder"),
        });
    for face in 0..6 {
        let view = face_view(&env_cube, face, 0);
        render_fullscreen(
            &mut encoder,
            &view,
            &env_pipeline,
            &env_bind_group,
            (face as usize * UBO_STRIDE as usize) as u32,
            &vbo,
            "wgpu ibl env pass",
        );
    }
    for face in 0..6 {
        let view = face_view(&irradiance_texture, face, 0);
        render_fullscreen(
            &mut encoder,
            &view,
            &irradiance_pipeline,
            &cube_bind_group,
            ((ENV_PASS_COUNT + face as usize) * UBO_STRIDE as usize) as u32,
            &vbo,
            "wgpu ibl irradiance pass",
        );
    }
    for mip in 0..PREFILTER_MIPS {
        for face in 0..6 {
            let view = face_view(&prefiltered_texture, face, mip);
            let slot = ENV_PASS_COUNT + IRRADIANCE_PASS_COUNT + mip as usize * 6 + face as usize;
            render_fullscreen(
                &mut encoder,
                &view,
                &prefilter_pipeline,
                &cube_bind_group,
                (slot * UBO_STRIDE as usize) as u32,
                &vbo,
                "wgpu ibl prefilter pass",
            );
        }
    }
    let brdf_view = brdf_texture.create_view(&TextureViewDescriptor::default());
    render_fullscreen(
        &mut encoder,
        &brdf_view,
        &brdf_pipeline,
        &brdf_bind_group,
        (BRDF_SLOT * UBO_STRIDE as usize) as u32,
        &vbo,
        "wgpu ibl brdf pass",
    );
    core.queue.submit(Some(encoder.finish()));
    core.wait_for_gpu();

    let irradiance_cube_view = cube_view(&irradiance_texture, "wgpu ibl irradiance cube");
    let prefiltered_cube_view = cube_view(&prefiltered_texture, "wgpu ibl prefiltered cube");
    let sampler = create_sampler(&core.device);
    let params = core
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("wgpu ibl params"),
            contents: &params_bytes([1.0, 1.0, (PREFILTER_MIPS - 1) as f32, 0.0]),
            usage: BufferUsages::UNIFORM,
        });
    let bind_group = core.device.create_bind_group(&BindGroupDescriptor {
        label: Some("wgpu ibl bind group"),
        layout: &bgl,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(&irradiance_cube_view),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::TextureView(&prefiltered_cube_view),
            },
            BindGroupEntry {
                binding: 2,
                resource: BindingResource::TextureView(&brdf_view),
            },
            BindGroupEntry {
                binding: 3,
                resource: BindingResource::Sampler(&sampler),
            },
            BindGroupEntry {
                binding: 4,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &params,
                    offset: 0,
                    size: NonZeroU64::new(UBO_SIZE),
                }),
            },
        ],
    });
    let bytes = cube_bytes(ENV_CUBE_SIZE, 1)
        + cube_bytes(IRRADIANCE_CUBE_SIZE, 1)
        + cube_bytes(PREFILTER_CUBE_SIZE, PREFILTER_MIPS)
        + u64::from(BRDF_LUT_SIZE) * u64::from(BRDF_LUT_SIZE) * 8
        + UBO_SIZE;
    core.track_alloc(bytes);
    Ok(IblResources {
        irradiance_texture,
        irradiance_cube_view,
        prefiltered_texture,
        prefiltered_cube_view,
        brdf_texture,
        brdf_view,
        sampler,
        params,
        bind_group,
        bytes,
    })
}

#[allow(clippy::too_many_arguments)]
fn render_fullscreen(
    encoder: &mut wgpu::CommandEncoder,
    view: &TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &BindGroup,
    dynamic_offset: u32,
    vbo: &Buffer,
    label: &'static str,
) {
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: LoadOp::Clear(Color::TRANSPARENT),
                store: StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[dynamic_offset]);
    pass.set_vertex_buffer(0, vbo.slice(..));
    pass.draw(0..3, 0..1);
}
