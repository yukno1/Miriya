//! wgpu surface 配置、呈现模式选择与后处理附件重建。

use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindingResource,
    BufferDescriptor, BufferUsages, CompositeAlphaMode, Extent3d, PresentMode, Sampler,
    SurfaceConfiguration, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    TextureView, TextureViewDescriptor,
};

use crate::frame::{MAX_FRAMES_IN_FLIGHT, POST_UBO_SIZE};

use super::{PostTargets, WgpuCore};

impl WgpuCore {
    /// 首次配置 surface：优先 sRGB 格式、Immediate 呈现模式与 Opaque alpha。
    pub(crate) fn configure_surface(&mut self, width: u32, height: u32) -> Result<(), String> {
        // 最小化/`--width 0` 时尺寸为 0，而 SurfaceConfiguration 要求非零；
        // 以 1x1 配置，恢复非零尺寸后由 `resize` 重新配置（config 始终存在）。
        let width = width.max(1);
        let height = height.max(1);
        let surface = self
            .surface
            .as_ref()
            .ok_or_else(|| "surface 尚未创建".to_string())?;
        let caps = surface.get_capabilities(&self.adapter);
        let mut config: SurfaceConfiguration = surface
            .get_default_config(&self.adapter, width, height)
            .ok_or_else(|| "适配器不支持该 surface".to_string())?;
        config.format = caps
            .formats
            .iter()
            .copied()
            .find(TextureFormat::is_srgb)
            .unwrap_or(config.format);
        config.present_mode = if caps.present_modes.contains(&PresentMode::Immediate) {
            PresentMode::Immediate
        } else {
            PresentMode::Fifo
        };
        config.alpha_mode = if caps.alpha_modes.contains(&CompositeAlphaMode::Opaque) {
            CompositeAlphaMode::Opaque
        } else {
            CompositeAlphaMode::Auto
        };
        config.desired_maximum_frame_latency = MAX_FRAMES_IN_FLIGHT as u32;
        surface.configure(&self.device, &config);

        self.surface_format = Some(format!("{:?}", config.format));
        self.present_mode = Some(format!("{:?}", config.present_mode));
        self.swapchain_image_count = 0; // wgpu 不暴露交换链图像数。
        self.config = Some(config);
        // 先按最终 surface 格式重建管线，再用新 BGL 创建 bind group。
        if self
            .pipeline
            .as_ref()
            .is_some_and(|pipeline| pipeline.format != self.config.as_ref().expect("刚配置").format)
        {
            self.init_pipeline()?;
        }
        self.recreate_depth(width, height)?;
        self.recreate_hdr(width, height)?;
        self.recreate_post(width, height)
    }

    /// 窗口尺寸变化后重新配置交换链并重建全部附件。
    pub(crate) fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.surface.is_none() || width == 0 || height == 0 {
            return Ok(());
        }
        let mut config = self
            .config
            .clone()
            .ok_or_else(|| "surface 尚未配置".to_string())?;
        if config.width == width && config.height == height {
            return Ok(());
        }
        config.width = width;
        config.height = height;
        self.surface
            .as_ref()
            .expect("surface 存在")
            .configure(&self.device, &config);
        self.config = Some(config);
        self.recreate_depth(width, height)?;
        self.recreate_hdr(width, height)?;
        self.recreate_post(width, height)
    }

    fn recreate_depth(&mut self, width: u32, height: u32) -> Result<(), String> {
        // 先置空引用再让旧纹理随作用域结束释放，避免新旧附件同时存活。
        self.depth_view = None;
        self.depth = None;
        if self.depth_bytes > 0 {
            self.track_free(self.depth_bytes);
            self.depth_bytes = 0;
        }
        let texture = self.device.create_texture(&TextureDescriptor {
            label: Some("wgpu depth"),
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Depth32Float,
            usage: TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        self.depth_bytes = u64::from(width) * u64::from(height) * 4;
        self.track_alloc(self.depth_bytes);
        self.depth = Some(texture);
        self.depth_view = Some(view);
        Ok(())
    }

    /// 重建 HDR 渲染目标：几何 pass 写入，SSAO / Bloom / tonemap 采样。
    /// alpha 通道由 pbr_wgpu.slang 写入视空间线性深度。
    fn recreate_hdr(&mut self, width: u32, height: u32) -> Result<(), String> {
        self.hdr_view = None;
        self.hdr_texture = None;
        self.hdr_bind_group = None;
        if self.hdr_bytes > 0 {
            self.track_free(self.hdr_bytes);
            self.hdr_bytes = 0;
        }

        let texture = self.device.create_texture(&TextureDescriptor {
            label: Some("wgpu hdr color"),
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba16Float,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        self.hdr_bytes = u64::from(width) * u64::from(height) * 8;
        self.track_alloc(self.hdr_bytes);
        self.hdr_texture = Some(texture);
        self.hdr_view = Some(view);
        Ok(())
    }

    fn create_post_buffer(&mut self, label: &'static str) -> wgpu::Buffer {
        self.device.create_buffer(&BufferDescriptor {
            label: Some(label),
            size: POST_UBO_SIZE,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn post_bind_group(
        &self,
        bgl: &BindGroupLayout,
        sampler: &Sampler,
        ubo: &wgpu::Buffer,
        source: &TextureView,
    ) -> BindGroup {
        self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("wgpu post bind group"),
            layout: bgl,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::Buffer(ubo.as_entire_buffer_binding()),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(source),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    /// 重建 M5 批次 D 的 SSAO / Bloom 目标与逐 pass bind group。
    fn recreate_post(&mut self, width: u32, height: u32) -> Result<(), String> {
        // `PostTargets::bytes` 已包含全部后处理 UBO，不能再按缓冲区数量二次扣减。
        let old_bytes = self
            .post_targets
            .as_ref()
            .map_or(0, |targets| targets.bytes);
        if old_bytes > 0 {
            self.track_free(old_bytes);
        }
        self.post_targets = None;
        self.post_buffers.clear();
        self.post_pass_sizes.clear();
        self.ssao_bind_group = None;
        self.ssao_blur_bind_group = None;
        self.bloom_down_bind_groups.clear();
        self.bloom_up_bind_groups.clear();
        self.hdr_bind_group = None;
        self.bloom_levels = 0;

        let hdr_view = self
            .hdr_view
            .as_ref()
            .ok_or_else(|| "HDR 目标尚未初始化".to_string())?
            .clone();
        let (post_bgl, post_sampler, tonemap_bgl, tonemap_sampler) = {
            let pipeline = self
                .pipeline
                .as_ref()
                .ok_or_else(|| "管线尚未初始化".to_string())?;
            (
                pipeline.post_bgl.clone(),
                pipeline.post_sampler.clone(),
                pipeline.tonemap_bgl.clone(),
                pipeline.tonemap_sampler.clone(),
            )
        };

        let ao_w = (width / 2).max(1);
        let ao_h = (height / 2).max(1);
        let levels = ((width.min(height) as f32).log2() as usize)
            .saturating_sub(3)
            .clamp(2, 6);
        let mip_size = |level: usize| -> (u32, u32) {
            (
                (width >> (level + 1)).max(1),
                (height >> (level + 1)).max(1),
            )
        };

        let make_texture = |label: &'static str, w: u32, h: u32, format: TextureFormat| {
            let texture = self.device.create_texture(&TextureDescriptor {
                label: Some(label),
                size: Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&TextureViewDescriptor::default());
            (texture, view)
        };

        let (ssao, ssao_view) = make_texture("wgpu ssao", ao_w, ao_h, TextureFormat::Rgba8Unorm);
        let (ssao_blur, ssao_blur_view) =
            make_texture("wgpu ssao blur", ao_w, ao_h, TextureFormat::Rgba8Unorm);
        let mut bloom_mips = Vec::with_capacity(levels);
        let mut bloom_mip_views = Vec::with_capacity(levels);
        for level in 0..levels {
            let (w, h) = mip_size(level);
            let (texture, view) = make_texture("wgpu bloom mip", w, h, TextureFormat::Rgba16Float);
            bloom_mips.push(texture);
            bloom_mip_views.push(view);
        }
        let (bloom_composite, bloom_composite_view) = make_texture(
            "wgpu bloom composite",
            width,
            height,
            TextureFormat::Rgba16Float,
        );

        let bytes = u64::from(ao_w) * u64::from(ao_h) * 4 * 2
            + (0..levels).fold(0_u64, |total, level| {
                let (w, h) = mip_size(level);
                total + u64::from(w) * u64::from(h) * 8
            })
            + u64::from(width) * u64::from(height) * 8
            + (2 * levels + 1) as u64 * POST_UBO_SIZE;
        self.track_alloc(bytes);

        // UBO 顺序：ssao、blur、bloom_down[0..levels]、bloom_up（从粗到细）。
        let mut sizes: Vec<(u32, u32)> = Vec::with_capacity(2 * levels + 1);
        sizes.push((width, height));
        sizes.push((ao_w, ao_h));
        for level in 0..levels {
            sizes.push(if level == 0 {
                (width, height)
            } else {
                mip_size(level - 1)
            });
        }
        for up_index in 0..levels - 1 {
            sizes.push(mip_size(levels - 1 - up_index));
        }
        for (index, _) in sizes.iter().enumerate() {
            let buffer = self.create_post_buffer(match index {
                0 => "wgpu ssao ubo",
                1 => "wgpu ssao blur ubo",
                _ if index < 2 + levels => "wgpu bloom down ubo",
                _ => "wgpu bloom up ubo",
            });
            self.post_buffers.push(buffer);
        }
        self.post_pass_sizes = sizes;

        let ssao_ubo = &self.post_buffers[0];
        self.ssao_bind_group =
            Some(self.post_bind_group(&post_bgl, &post_sampler, ssao_ubo, &hdr_view));
        let blur_ubo = &self.post_buffers[1];
        self.ssao_blur_bind_group =
            Some(self.post_bind_group(&post_bgl, &post_sampler, blur_ubo, &ssao_view));

        for level in 0..levels {
            let source = if level == 0 {
                &hdr_view
            } else {
                &bloom_mip_views[level - 1]
            };
            let ubo = &self.post_buffers[2 + level];
            self.bloom_down_bind_groups.push(self.post_bind_group(
                &post_bgl,
                &post_sampler,
                ubo,
                source,
            ));
        }
        for up_index in 0..levels - 1 {
            let level = levels - 2 - up_index;
            let ubo = &self.post_buffers[2 + levels + up_index];
            self.bloom_up_bind_groups.push(self.post_bind_group(
                &post_bgl,
                &post_sampler,
                ubo,
                &bloom_mip_views[level + 1],
            ));
        }

        self.hdr_bind_group = Some(self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("wgpu tonemap bind group"),
            layout: &tonemap_bgl,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&hdr_view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&tonemap_sampler),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::TextureView(&bloom_composite_view),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::TextureView(&ssao_blur_view),
                },
            ],
        }));

        self.bloom_levels = levels;
        self.post_targets = Some(PostTargets {
            ssao,
            ssao_view,
            ssao_blur,
            ssao_blur_view,
            bloom_mips,
            bloom_mip_views,
            bloom_composite,
            bloom_composite_view,
            bytes,
        });
        Ok(())
    }
}
