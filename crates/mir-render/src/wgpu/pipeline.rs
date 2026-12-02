//! wgpu PBR 图形管线（M5 批次 B）：set1 纹理采样 + set2 多光源。
//!
//! Vulkan 回退路径仍用旧的 `pbr.spv`（批次 A 功能水平），本管线使用
//! `pbr_wgpu.spv`；两个变体待 Vulkan 恢复开发后收敛（M5 计划 §9）。

use wgpu::util::{BufferInitDescriptor, DeviceExt};
use wgpu::{
    AddressMode, BindGroupLayout, BindGroupLayoutDescriptor, BindGroupLayoutEntry, BindingType,
    BlendFactor, BlendOperation, BlendState, Buffer, BufferBindingType, ColorTargetState,
    ColorWrites, CompareFunction, DepthBiasState, DepthStencilState, Face, FilterMode,
    FragmentState, FrontFace, MipmapFilterMode, MultisampleState, PipelineLayout,
    PipelineLayoutDescriptor, PrimitiveState, RenderPipeline, RenderPipelineDescriptor, Sampler,
    SamplerBindingType, SamplerDescriptor, ShaderModule, ShaderStages, StencilState, TextureFormat,
    TextureSampleType, TextureViewDimension, VertexAttribute, VertexBufferLayout, VertexFormat,
    VertexState, VertexStepMode,
};

use crate::frame::PUSH_CONSTANT_SIZE;
use crate::mesh::Vertex;

use super::WgpuCore;
use super::ibl;
use super::shadow;

/// 管线与描述符布局；相机/材质 bind group 由 frame.rs / resources.rs 创建。
pub(crate) struct PipelineResources {
    pub(crate) camera_bgl: BindGroupLayout,
    pub(crate) material_bgl: BindGroupLayout,
    pub(crate) lights_bgl: BindGroupLayout,
    /// M5 批次 E：PBR set 3（IBL 环境贴图 + 参数）。
    pub(crate) ibl_bgl: BindGroupLayout,
    /// M5 批次 F：阴影 pass set 0（仅 ShadowUbo）。
    pub(crate) shadow_view_bgl: BindGroupLayout,
    /// M5 批次 F：PBR set 4（ShadowUbo + 4 张深度图 + comparison sampler）。
    pub(crate) shadow_sample_bgl: BindGroupLayout,
    /// M5 批次 F：depth-only 阴影管线。
    pub(crate) shadow_pipeline: RenderPipeline,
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
    /// M5 批次 D：后处理公共 BGL/采样器与四条全屏管线。
    pub(crate) post_bgl: BindGroupLayout,
    pub(crate) post_sampler: Sampler,
    #[allow(dead_code)] // 管线创建后由 wgpu 内部持有；保留以免布局提前释放。
    pub(crate) post_layout: PipelineLayout,
    pub(crate) ssao_pipeline: RenderPipeline,
    pub(crate) ssao_blur_pipeline: RenderPipeline,
    pub(crate) bloom_down_pipeline: RenderPipeline,
    pub(crate) bloom_up_pipeline: RenderPipeline,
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

    /// 创建复用静态全屏三角形 VBO 的后处理管线；`blend` 用于 Bloom 上采样叠加。
    pub(crate) fn create_fullscreen_pipeline(
        &self,
        module: &ShaderModule,
        layout: &PipelineLayout,
        format: TextureFormat,
        label: &'static str,
        blend: Option<BlendState>,
    ) -> RenderPipeline {
        self.device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: VertexState {
                    module,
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
                    module,
                    entry_point: Some("fragmentMain"),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState {
                        format,
                        blend,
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
            })
    }

    /// M5 批次 F：depth-only CSM 管线；只写深度，无 fragment 阶段与颜色附件。
    fn create_shadow_pipeline(&self, shadow_view_bgl: &BindGroupLayout) -> RenderPipeline {
        let module = self.device.create_shader_module(wgpu::include_spirv!(
            "../../../../shaders/shadow/shadow.spv"
        ));
        let layout = self
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("wgpu shadow layout"),
                bind_group_layouts: &[Some(shadow_view_bgl)],
                immediate_size: PUSH_CONSTANT_SIZE,
            });
        self.device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("wgpu csm depth only"),
                layout: Some(&layout),
                vertex: VertexState {
                    module: &module,
                    entry_point: Some("vertexMain"),
                    compilation_options: Default::default(),
                    buffers: &[Some(VertexBufferLayout {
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
                    })],
                },
                fragment: None,
                primitive: PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: FrontFace::Cw,
                    // 光源空间绕序可能与主 pass 相反；先关闭剔除避免漏影。
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(DepthStencilState {
                    format: TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(CompareFunction::LessEqual),
                    stencil: StencilState::default(),
                    bias: DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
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

        // set 3：IBL 环境贴图（M5 批次 E）。cubemap 面序与 ibl.rs 的预计算一致。
        let cube_entry = |binding: u32| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: true },
                view_dimension: TextureViewDimension::Cube,
                multisampled: false,
            },
            count: None,
        };
        let ibl_bgl = self
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("wgpu ibl bgl"),
                entries: &[
                    cube_entry(0),
                    cube_entry(1),
                    BindGroupLayoutEntry {
                        binding: 2,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Texture {
                            sample_type: TextureSampleType::Float { filterable: true },
                            view_dimension: TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    BindGroupLayoutEntry {
                        binding: 3,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Sampler(SamplerBindingType::Filtering),
                        count: None,
                    },
                    BindGroupLayoutEntry {
                        binding: 4,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Buffer {
                            ty: BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });

        // M5 批次 F：阴影 pass 的 set 0 只绑定 ShadowUbo；主 PBR 的 set 4 额外采样深度图。
        let shadow_view_bgl = self
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("wgpu shadow view bgl"),
                entries: &[BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::VERTEX,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });
        let mut shadow_sample_entries = vec![BindGroupLayoutEntry {
            binding: 0,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }];
        for binding in 1..=4_u32 {
            shadow_sample_entries.push(BindGroupLayoutEntry {
                binding,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Depth,
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            });
        }
        shadow_sample_entries.push(BindGroupLayoutEntry {
            binding: 5,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Sampler(SamplerBindingType::Comparison),
            count: None,
        });
        let shadow_sample_bgl = self
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("wgpu shadow sample bgl"),
                entries: &shadow_sample_entries,
            });

        let layout = self
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("wgpu pbr layout"),
                bind_group_layouts: &[
                    Some(&camera_bgl),
                    Some(&material_bgl),
                    Some(&lights_bgl),
                    Some(&ibl_bgl),
                    Some(&shadow_sample_bgl),
                ],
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
        let shadow_pipeline = self.create_shadow_pipeline(&shadow_view_bgl);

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
                    BindGroupLayoutEntry {
                        binding: 2,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Texture {
                            sample_type: TextureSampleType::Float { filterable: true },
                            view_dimension: TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    BindGroupLayoutEntry {
                        binding: 3,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Texture {
                            sample_type: TextureSampleType::Float { filterable: true },
                            view_dimension: TextureViewDimension::D2,
                            multisampled: false,
                        },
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

        // M5 批次 D：SSAO / 双边模糊 / Bloom 共享同一后处理 BGL。
        // binding0 是每 pass 单独的 UBO（源 texel 不同），binding1 源纹理，binding2 采样器。
        let post_bgl = self
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("wgpu post bgl"),
                entries: &[
                    BindGroupLayoutEntry {
                        binding: 0,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Buffer {
                            ty: BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    BindGroupLayoutEntry {
                        binding: 1,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Texture {
                            sample_type: TextureSampleType::Float { filterable: true },
                            view_dimension: TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    BindGroupLayoutEntry {
                        binding: 2,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Sampler(SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let post_sampler = tonemap_sampler.clone();
        let post_layout = self
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("wgpu post layout"),
                bind_group_layouts: &[Some(&post_bgl)],
                immediate_size: 0,
            });
        let ssao_module = self
            .device
            .create_shader_module(wgpu::include_spirv!("../../../../shaders/post/ssao.spv"));
        let ssao_blur_module = self.device.create_shader_module(wgpu::include_spirv!(
            "../../../../shaders/post/ssao_blur.spv"
        ));
        let bloom_down_module = self.device.create_shader_module(wgpu::include_spirv!(
            "../../../../shaders/post/bloom_down.spv"
        ));
        let bloom_up_module = self.device.create_shader_module(wgpu::include_spirv!(
            "../../../../shaders/post/bloom_up.spv"
        ));
        let ssao_pipeline = self.create_fullscreen_pipeline(
            &ssao_module,
            &post_layout,
            TextureFormat::Rgba8Unorm,
            "wgpu ssao",
            None,
        );
        let ssao_blur_pipeline = self.create_fullscreen_pipeline(
            &ssao_blur_module,
            &post_layout,
            TextureFormat::Rgba8Unorm,
            "wgpu ssao blur",
            None,
        );
        let bloom_down_pipeline = self.create_fullscreen_pipeline(
            &bloom_down_module,
            &post_layout,
            TextureFormat::Rgba16Float,
            "wgpu bloom down",
            None,
        );
        let additive = BlendState {
            color: wgpu::BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
        };
        let bloom_up_pipeline = self.create_fullscreen_pipeline(
            &bloom_up_module,
            &post_layout,
            TextureFormat::Rgba16Float,
            "wgpu bloom up",
            Some(additive),
        );

        self.pipeline = Some(PipelineResources {
            camera_bgl,
            material_bgl,
            lights_bgl,
            ibl_bgl,
            shadow_view_bgl,
            shadow_sample_bgl,
            shadow_pipeline,
            tonemap_bgl,
            tonemap_sampler,
            layout,
            pipeline,
            hdr_pipeline,
            tonemap_pipeline,
            post_bgl,
            post_sampler,
            post_layout,
            ssao_pipeline,
            ssao_blur_pipeline,
            bloom_down_pipeline,
            bloom_up_pipeline,
            fullscreen_vbo,
            format,
        });
        // 默认纹理先于默认材质：材质 bind group 需要采样它们。
        self.create_default_textures()?;
        // 默认材质（白色）随管线创建，供无效/缺失材质句柄回退。
        self.create_default_material()?;
        // BGL 随 surface 格式重建；IBL 资源常驻，只需重建 bind group。
        if self.ibl_resources.is_none() {
            ibl::create_default_ibl(self)?;
        } else {
            ibl::rebuild_ibl_bind_group(self)?;
        }
        if self.shadow_resources.is_some() {
            shadow::rebuild_shadow_bind_group(self)?;
        }
        Ok(())
    }
}
