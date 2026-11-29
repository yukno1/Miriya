//! wgpu PBR 图形管线（M5 批次 B）：set1 纹理采样 + set2 多光源。
//!
//! Vulkan 回退路径仍用旧的 `pbr.spv`（批次 A 功能水平），本管线使用
//! `pbr_wgpu.spv`；两个变体待 Vulkan 恢复开发后收敛（M5 计划 §9）。

use wgpu::util::{BufferInitDescriptor, DeviceExt};
use wgpu::{
    AddressMode, BindGroupLayout, BindGroupLayoutDescriptor, BindGroupLayoutEntry, BindingType,
    Buffer, BufferBindingType, ColorTargetState, ColorWrites, CompareFunction, DepthBiasState,
    DepthStencilState, Face, FilterMode, FragmentState, FrontFace, MipmapFilterMode,
    MultisampleState, PipelineLayout, PipelineLayoutDescriptor, PrimitiveState, RenderPipeline,
    RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor, ShaderModule,
    ShaderStages, StencilState, TextureFormat, TextureSampleType, TextureViewDimension,
    VertexAttribute, VertexBufferLayout, VertexFormat, VertexState, VertexStepMode,
};

use crate::frame::PUSH_CONSTANT_SIZE;
use crate::mesh::Vertex;

use super::WgpuCore;

/// 管线与描述符布局；相机/材质 bind group 由 frame.rs / resources.rs 创建。
pub(crate) struct PipelineResources {
    pub(crate) camera_bgl: BindGroupLayout,
    pub(crate) material_bgl: BindGroupLayout,
    pub(crate) lights_bgl: BindGroupLayout,
    /// tonemap 的 set 0（HDR 纹理 + sampler），由 `recreate_hdr` 生成 bind group。
    pub(crate) tonemap_bgl: BindGroupLayout,
    #[allow(dead_code)] // 由 HDR bind group 持有；保留以免提前释放。
    pub(crate) tonemap_sampler: Sampler,
    #[allow(dead_code)] // 由 bind group 持有；保留布局以免提前释放。
    pub(crate) layout: PipelineLayout,
    #[allow(dead_code)] // 直通 swapchain 的 PBR 管线，保留作回退/对照。
    pub(crate) pipeline: RenderPipeline,
    /// 几何 pass 写入 HDR 目标使用的 PBR 管线（M5 批次 C）。
    pub(crate) hdr_pipeline: RenderPipeline,
    /// 采样 HDR 并输出到 swapchain 的全屏管线。
    pub(crate) tonemap_pipeline: RenderPipeline,
    /// 静态全屏三角形顶点缓冲（NDC 大三角形）。
    pub(crate) fullscreen_vbo: Buffer,
    pub(crate) format: TextureFormat,
}

impl WgpuCore {
    /// 用同一着色器创建 PBR 管线；target format 决定直通 swapchain 还是写入 HDR。
    fn create_pbr_pipeline(
        &self,
        module: &ShaderModule,
        layout: &PipelineLayout,
        format: TextureFormat,
        label: &'static str,
    ) -> RenderPipeline {
        // 位置 @0 / 颜色 @1 / 法线 @2，stride 36，与 `Vertex` 和 pbr_wgpu.slang 一致。
        let vertex_buffers = [Some(VertexBufferLayout {
            array_stride: Vertex::SIZE as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &[
                VertexAttribute {
                    format: VertexFormat::Float32x3,
                    offset: 0,
                    shader_location: 0,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x3,
                    offset: 12,
                    shader_location: 1,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x3,
                    offset: 24,
                    shader_location: 2,
                },
            ],
        })];
        let targets = [Some(ColorTargetState {
            format,
            blend: None,
            write_mask: ColorWrites::ALL,
        })];
        self.device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: VertexState {
                    module,
                    entry_point: Some("vertexMain"),
                    compilation_options: Default::default(),
                    buffers: &vertex_buffers,
                },
                fragment: Some(FragmentState {
                    module,
                    entry_point: Some("fragmentMain"),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                // 模型空间逆时针绕序 + Vulkan 投影的 y 翻转：framebuffer 中为 CW。
                primitive: PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: FrontFace::Cw,
                    cull_mode: Some(Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(DepthStencilState {
                    format: TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(CompareFunction::Less),
                    stencil: StencilState::default(),
                    bias: DepthBiasState::default(),
                }),
                multisample: MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
    }

    pub(crate) fn init_pipeline(&mut self) -> Result<(), String> {
        let module = self
            .device
            .create_shader_module(wgpu::include_spirv!("../../../../shaders/pbr/pbr_wgpu.spv"));

        let camera_bgl = self
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("wgpu camera bgl"),
                entries: &[BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::VERTEX | ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });
        // set 1：binding0 = 材质 UBO；1..3 = 纹理；4..6 = 对应采样器。
        // 显式独立的 sampler 绑定与 pbr_wgpu.slang 的 SPIR-V  decoration 一一对应。
        let mut material_entries = vec![BindGroupLayoutEntry {
            binding: 0,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }];
        for binding in 1..=3_u32 {
            material_entries.push(BindGroupLayoutEntry {
                binding,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: true },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            });
        }
        for binding in 4..=6_u32 {
            material_entries.push(BindGroupLayoutEntry {
                binding,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Sampler(SamplerBindingType::Filtering),
                count: None,
            });
        }
        let material_bgl = self
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("wgpu material bgl"),
                entries: &material_entries,
            });

        // set 2：每帧光照 UBO（M5 批次 B）。
        let lights_bgl = self
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("wgpu lights bgl"),
                entries: &[BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let layout = self
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("wgpu pbr layout"),
                bind_group_layouts: &[Some(&camera_bgl), Some(&material_bgl), Some(&lights_bgl)],
                immediate_size: PUSH_CONSTANT_SIZE,
            });

        let format = self
            .config
            .as_ref()
            .map(|config| config.format)
            .unwrap_or(TextureFormat::Bgra8Unorm);
        // 直通旧管线保留作对照；几何 pass 使用 HDR 变体。
        let pipeline = self.create_pbr_pipeline(&module, &layout, format, "wgpu pbr (swapchain)");
        let hdr_pipeline = self.create_pbr_pipeline(
            &module,
            &layout,
            TextureFormat::Rgba16Float,
            "wgpu pbr (hdr)",
        );

        // 全屏 tonemap：set 0 = HDR 纹理 + sampler，无顶点缓冲、无 push constants。
        let tonemap_module = self
            .device
            .create_shader_module(wgpu::include_spirv!("../../../../shaders/post/tonemap.spv"));
        let tonemap_bgl = self
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("wgpu tonemap bgl"),
                entries: &[
                    BindGroupLayoutEntry {
                        binding: 0,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Texture {
                            sample_type: TextureSampleType::Float { filterable: true },
                            view_dimension: TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    BindGroupLayoutEntry {
                        binding: 1,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Sampler(SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let tonemap_sampler = self.device.create_sampler(&SamplerDescriptor {
            label: Some("wgpu hdr sampler"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            ..Default::default()
        });
        // NDC: (-1,-1) / (3,-1) / (-1,3)；显式写字节避免引入 bytemuck 依赖。
        let mut fullscreen_bytes = [0_u8; 24];
        for (index, (x, y)) in [
            (-1.0_f32, -1.0_f32),
            (3.0_f32, -1.0_f32),
            (-1.0_f32, 3.0_f32),
        ]
        .into_iter()
        .enumerate()
        {
            fullscreen_bytes[index * 8..index * 8 + 4].copy_from_slice(&x.to_ne_bytes());
            fullscreen_bytes[index * 8 + 4..index * 8 + 8].copy_from_slice(&y.to_ne_bytes());
        }
        let fullscreen_vbo = self.device.create_buffer_init(&BufferInitDescriptor {
            label: Some("wgpu fullscreen triangle"),
            contents: &fullscreen_bytes,
            usage: wgpu::BufferUsages::VERTEX,
        });
        let tonemap_layout = self
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("wgpu tonemap layout"),
                bind_group_layouts: &[Some(&tonemap_bgl)],
                immediate_size: 0,
            });
        let tonemap_pipeline = self
            .device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("wgpu tonemap"),
                layout: Some(&tonemap_layout),
                vertex: VertexState {
                    module: &tonemap_module,
                    entry_point: Some("vertexMain"),
                    compilation_options: Default::default(),
                    buffers: &[Some(VertexBufferLayout {
                        array_stride: 8,
                        step_mode: VertexStepMode::Vertex,
                        attributes: &[VertexAttribute {
                            format: VertexFormat::Float32x2,
                            offset: 0,
                            shader_location: 0,
                        }],
                    })],
                },
                fragment: Some(FragmentState {
                    module: &tonemap_module,
                    entry_point: Some("fragmentMain"),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState {
                        format,
                        blend: None,
                        write_mask: ColorWrites::ALL,
                    })],
                }),
                primitive: PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });

        self.pipeline = Some(PipelineResources {
            camera_bgl,
            material_bgl,
            lights_bgl,
            tonemap_bgl,
            tonemap_sampler,
            layout,
            pipeline,
            hdr_pipeline,
            tonemap_pipeline,
            fullscreen_vbo,
            format,
        });
        // 默认纹理先于默认材质：材质 bind group 需要采样它们。
        self.create_default_textures()?;
        // 默认材质（白色）随管线创建，供无效/缺失材质句柄回退。
        self.create_default_material()?;
        Ok(())
    }
}
