//! 每帧录制与呈现：RenderGraph 负责 pass 执行序/DOT，wgpu 负责同步与资源状态。

use wgpu::{
    Color, CommandEncoderDescriptor, CurrentSurfaceTexture, IndexFormat, LoadOp, Operations,
    RenderPassColorAttachment, RenderPassDepthStencilAttachment, RenderPassDescriptor, StoreOp,
    TextureViewDescriptor,
};

use crate::frame::{
    CameraFrame, DrawInstance, MAX_FRAMES_IN_FLIGHT, PushConstants, post_ubo_bytes,
    push_constant_bytes,
};
use crate::graph::{self, GRAPH_DUMP_PATH};

use super::WgpuCore;

impl WgpuCore {
    /// 录制一帧：获取交换链纹理 → 按 RenderGraph 的 pass 序绘制 → 提交并呈现。
    /// headless 或窗口被遮挡时为空操作。
    pub(crate) fn render_frame(
        &mut self,
        clear_color: [f32; 4],
        width: u32,
        height: u32,
        camera: CameraFrame,
        draws: &[DrawInstance],
    ) -> Result<(), String> {
        if self.surface.is_none() {
            return Ok(());
        }
        if self
            .config
            .as_ref()
            .is_some_and(|config| config.width != width || config.height != height)
        {
            self.resize(width, height)?;
        }

        let frame_graph =
            graph::build_frame_graph_post(draws, self.bloom_levels, self.shadows.enabled);
        let compiled = frame_graph
            .compile()
            .map_err(|error| format!("RenderGraph 编译失败：{error}"))?;
        let pass_count = compiled.pass_order.len();
        let timing_enabled = self
            .timing
            .as_ref()
            .is_some_and(|timing| timing.can_time(pass_count));
        if let Some(timing) = self.timing.as_mut() {
            timing.set_pass_names(
                compiled
                    .pass_order
                    .iter()
                    .map(|id| frame_graph.passes()[id.0].name.clone())
                    .collect(),
            );
        }
        if self.graph_dump {
            self.write_graph_dump(&frame_graph, &compiled);
        }

        // surface 借用只到 acquire 结束；Outdated 分支需要 &mut self 重建配置。
        let acquisition = self
            .surface
            .as_ref()
            .expect("surface 存在")
            .get_current_texture();
        let surface_texture = match acquisition {
            CurrentSurfaceTexture::Success(texture)
            | CurrentSurfaceTexture::Suboptimal(texture) => texture,
            CurrentSurfaceTexture::Outdated => {
                // 尺寸未变时 `resize` 会提前返回，Outdated 必须无条件重新配置。
                if let Some(config) = self.config.as_ref() {
                    self.surface
                        .as_ref()
                        .expect("surface 存在")
                        .configure(&self.device, config);
                }
                return Ok(());
            }
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => return Ok(()),
            // surface 丢失是真实错误：静默返回会让窗口永久不刷新且无上报。
            CurrentSurfaceTexture::Lost => {
                return Err("surface 已丢失，需要重新创建渲染上下文".to_string());
            }
            CurrentSurfaceTexture::Validation => {
                return Err("surface 获取失败（wgpu 校验错误）".to_string());
            }
        };

        // 非阻塞驱动上一帧的映射回调；未就绪的槽位保持 Pending，下一帧跳过采样。
        let device = self.device.clone();
        let queue = self.queue.clone();
        if let Some(timing) = self.timing.as_mut() {
            timing.poll_results(&device);
        }

        let lights = self.lights.clone();
        self.write_camera(camera);
        self.write_lights(&lights);
        self.write_shadows();
        // 后处理 UBO 每帧刷新；不同 pass 的 screen_params.zw 指向各自输入 texel。
        for (index, (buffer, &(source_width, source_height))) in self
            .post_buffers
            .iter()
            .zip(self.post_pass_sizes.iter())
            .enumerate()
        {
            // buffer 顺序：0=ssao、1=blur、2=首级 bloom_down、其余为后续下采样/上采样。
            let bytes = post_ubo_bytes(camera.view_proj, source_width, source_height, index == 2);
            queue.write_buffer(buffer, 0, &bytes);
        }

        let view = surface_texture
            .texture
            .create_view(&TextureViewDescriptor::default());
        let depth_view = self
            .depth_view
            .as_ref()
            .ok_or_else(|| "深度资源未初始化".to_string())?
            .clone();
        let (
            hdr_pipeline,
            shadow_pipeline,
            tonemap_pipeline,
            ssao_pipeline,
            ssao_blur_pipeline,
            bloom_down_pipeline,
            bloom_up_pipeline,
            fullscreen_vbo,
        ) = {
            let resources = self
                .pipeline
                .as_ref()
                .ok_or_else(|| "管线未初始化".to_string())?;
            (
                resources.hdr_pipeline.clone(),
                resources.shadow_pipeline.clone(),
                resources.tonemap_pipeline.clone(),
                resources.ssao_pipeline.clone(),
                resources.ssao_blur_pipeline.clone(),
                resources.bloom_down_pipeline.clone(),
                resources.bloom_up_pipeline.clone(),
                resources.fullscreen_vbo.clone(),
            )
        };
        let hdr_view = self
            .hdr_view
            .as_ref()
            .ok_or_else(|| "HDR 渲染目标未初始化".to_string())?
            .clone();
        let (ssao_view, ssao_blur_view, bloom_mip_views, bloom_composite_view) = {
            let targets = self
                .post_targets
                .as_ref()
                .ok_or_else(|| "后处理目标未初始化".to_string())?;
            (
                targets.ssao_view.clone(),
                targets.ssao_blur_view.clone(),
                targets.bloom_mip_views.clone(),
                targets.bloom_composite_view.clone(),
            )
        };
        let hdr_bind_group = self
            .hdr_bind_group
            .as_ref()
            .ok_or_else(|| "HDR bind group 未初始化".to_string())?
            .clone();
        let ssao_bind_group = self
            .ssao_bind_group
            .as_ref()
            .ok_or_else(|| "SSAO bind group 未初始化".to_string())?
            .clone();
        let ssao_blur_bind_group = self
            .ssao_blur_bind_group
            .as_ref()
            .ok_or_else(|| "SSAO 模糊 bind group 未初始化".to_string())?
            .clone();
        let bloom_down_bind_groups = self.bloom_down_bind_groups.clone();
        let bloom_up_bind_groups = self.bloom_up_bind_groups.clone();
        let bloom_levels = self.bloom_levels;
        let camera_bind_group = self.camera_frames[self.frame_index].bind_group.clone();
        let light_bind_group = self.camera_frames[self.frame_index]
            .light_bind_group
            .clone();
        let ibl_bind_group = self
            .ibl_resources
            .as_ref()
            .ok_or_else(|| "IBL 资源未初始化".to_string())?
            .bind_group
            .clone();
        let (shadow_views, shadow_view_bind_group, shadow_bind_group) = {
            let resources = self
                .shadow_resources
                .as_ref()
                .ok_or_else(|| "CSM 资源未初始化".to_string())?;
            (
                resources.views.clone(),
                resources.view_bind_group.clone(),
                resources.bind_group.clone(),
            )
        };
        let clear = Color {
            r: f64::from(clear_color[0]),
            g: f64::from(clear_color[1]),
            b: f64::from(clear_color[2]),
            a: f64::from(clear_color[3]),
        };
        // HDR alpha 是视空间深度约定（0 = 背景，SSAO 据此跳过）；不能沿用清屏色 alpha。
        let hdr_clear = Color { a: 0.0, ..clear };
        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("wgpu frame encoder"),
            });

        for (position, pass_id) in compiled.pass_order.iter().enumerate() {
            let pass_desc = &frame_graph.passes()[pass_id.0];
            let timestamp_writes = if timing_enabled {
                self.timing
                    .as_ref()
                    .and_then(|timing| timing.timestamp_writes(position))
            } else {
                None
            };
            match pass_desc.name.as_str() {
                // M5 批次 F：depth-only 级联阴影 pass，写入对应的 Depth32Float 阴影图。
                name if name.starts_with("shadow_cascade") => {
                    let cascade: usize = name
                        .trim_start_matches("shadow_cascade")
                        .parse()
                        .unwrap_or(usize::MAX);
                    let Some(shadow_view) = shadow_views.get(cascade) else {
                        continue;
                    };
                    let depth = RenderPassDepthStencilAttachment {
                        view: shadow_view,
                        depth_ops: Some(Operations {
                            load: LoadOp::Clear(1.0),
                            store: StoreOp::Store,
                        }),
                        stencil_ops: None,
                    };
                    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                        label: Some(&pass_desc.name),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(depth),
                        timestamp_writes,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&shadow_pipeline);
                    pass.set_bind_group(0, &shadow_view_bind_group, &[]);
                    for draw in draws {
                        let Some(mesh) = self.meshes.get(draw.mesh.index(), draw.mesh.generation())
                        else {
                            continue;
                        };
                        let constants = PushConstants {
                            model: draw.data.model.to_cols_array(),
                            tint: [cascade as f32, 0.0, 0.0, 0.0],
                        };
                        pass.set_immediates(0, push_constant_bytes(&constants));
                        pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                        pass.set_index_buffer(mesh.index_buffer.slice(..), IndexFormat::Uint32);
                        pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                    }
                }
                // 几何 pass：写入 HDR（alpha 为视空间深度）+ depth。
                "main_geometry" => {
                    let color = RenderPassColorAttachment {
                        view: &hdr_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: LoadOp::Clear(hdr_clear),
                            store: StoreOp::Store,
                        },
                    };
                    let depth = RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(Operations {
                            load: LoadOp::Clear(1.0),
                            store: StoreOp::Store,
                        }),
                        stencil_ops: None,
                    };
                    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                        label: Some(&pass_desc.name),
                        color_attachments: &[Some(color)],
                        depth_stencil_attachment: Some(depth),
                        timestamp_writes,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&hdr_pipeline);
                    pass.set_bind_group(0, &camera_bind_group, &[]);
                    pass.set_bind_group(2, &light_bind_group, &[]);
                    pass.set_bind_group(3, &ibl_bind_group, &[]);
                    pass.set_bind_group(4, &shadow_bind_group, &[]);
                    for draw in draws {
                        let Some(mesh) = self.meshes.get(draw.mesh.index(), draw.mesh.generation())
                        else {
                            continue;
                        };
                        let material = draw
                            .material
                            .and_then(|handle| {
                                self.materials.get(handle.index(), handle.generation())
                            })
                            .or(self.default_material.as_ref());
                        let Some(material) = material else {
                            continue;
                        };
                        pass.set_bind_group(1, &material.bind_group, &[]);
                        let constants = PushConstants {
                            model: draw.data.model.to_cols_array(),
                            tint: draw.data.tint,
                        };
                        // wgpu 30 将 SPIR-V PushConstant 翻译为 immediate 数据。
                        pass.set_immediates(0, push_constant_bytes(&constants));
                        pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                        pass.set_index_buffer(mesh.index_buffer.slice(..), IndexFormat::Uint32);
                        pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                    }
                }
                "ssao" => {
                    let color = RenderPassColorAttachment {
                        view: &ssao_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: LoadOp::Clear(Color::TRANSPARENT),
                            store: StoreOp::Store,
                        },
                    };
                    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                        label: Some(&pass_desc.name),
                        color_attachments: &[Some(color)],
                        depth_stencil_attachment: None,
                        timestamp_writes,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&ssao_pipeline);
                    pass.set_bind_group(0, &ssao_bind_group, &[]);
                    pass.set_vertex_buffer(0, fullscreen_vbo.slice(..));
                    pass.draw(0..3, 0..1);
                }
                "ssao_blur" => {
                    let color = RenderPassColorAttachment {
                        view: &ssao_blur_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: LoadOp::Clear(Color::TRANSPARENT),
                            store: StoreOp::Store,
                        },
                    };
                    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                        label: Some(&pass_desc.name),
                        color_attachments: &[Some(color)],
                        depth_stencil_attachment: None,
                        timestamp_writes,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&ssao_blur_pipeline);
                    pass.set_bind_group(0, &ssao_blur_bind_group, &[]);
                    pass.set_vertex_buffer(0, fullscreen_vbo.slice(..));
                    pass.draw(0..3, 0..1);
                }
                name if name.starts_with("bloom_down") => {
                    let level: usize = name
                        .trim_start_matches("bloom_down")
                        .parse()
                        .unwrap_or(usize::MAX);
                    let Some(target) = bloom_mip_views.get(level) else {
                        continue;
                    };
                    let Some(bind_group) = bloom_down_bind_groups.get(level) else {
                        continue;
                    };
                    let color = RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: LoadOp::Clear(Color::TRANSPARENT),
                            store: StoreOp::Store,
                        },
                    };
                    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                        label: Some(&pass_desc.name),
                        color_attachments: &[Some(color)],
                        depth_stencil_attachment: None,
                        timestamp_writes,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&bloom_down_pipeline);
                    pass.set_bind_group(0, bind_group, &[]);
                    pass.set_vertex_buffer(0, fullscreen_vbo.slice(..));
                    pass.draw(0..3, 0..1);
                }
                name if name.starts_with("bloom_up") => {
                    let level: usize = name
                        .trim_start_matches("bloom_up")
                        .parse()
                        .unwrap_or(usize::MAX);
                    let up_index = bloom_levels.saturating_sub(2).saturating_sub(level);
                    let Some(bind_group) = bloom_up_bind_groups.get(up_index) else {
                        continue;
                    };
                    let load = if up_index == 0 {
                        LoadOp::Clear(Color::TRANSPARENT)
                    } else {
                        // 后续上采样以加法混合叠加到已有合成结果。
                        LoadOp::Load
                    };
                    let color = RenderPassColorAttachment {
                        view: &bloom_composite_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load,
                            store: StoreOp::Store,
                        },
                    };
                    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                        label: Some(&pass_desc.name),
                        color_attachments: &[Some(color)],
                        depth_stencil_attachment: None,
                        timestamp_writes,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&bloom_up_pipeline);
                    pass.set_bind_group(0, bind_group, &[]);
                    pass.set_vertex_buffer(0, fullscreen_vbo.slice(..));
                    pass.draw(0..3, 0..1);
                }
                // tonemap：采样 HDR + Bloom + AO，ACES 后输出 swapchain。
                "tonemap" => {
                    let color = RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: LoadOp::Clear(Color::TRANSPARENT),
                            store: StoreOp::Store,
                        },
                    };
                    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                        label: Some(&pass_desc.name),
                        color_attachments: &[Some(color)],
                        depth_stencil_attachment: None,
                        timestamp_writes,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&tonemap_pipeline);
                    pass.set_bind_group(0, &hdr_bind_group, &[]);
                    pass.set_vertex_buffer(0, fullscreen_vbo.slice(..));
                    pass.draw(0..3, 0..1);
                }
                // 每帧图内不含 transfer pass；资源上传走 device.queue 的同步路径。
                // 未知 pass 必须报错：静默跳过会让 pass 改名后无声消失。
                other => {
                    return Err(format!("未处理的渲染 pass：{other}"));
                }
            }
        }

        if let Some(timing) = self.timing.as_mut() {
            timing.finish_and_submit(encoder, &queue, pass_count, timing_enabled);
        } else {
            queue.submit([encoder.finish()]);
        }
        queue.present(surface_texture);
        self.frame_index = (self.frame_index + 1) % MAX_FRAMES_IN_FLIGHT;
        Ok(())
    }

    fn write_graph_dump(
        &mut self,
        frame_graph: &graph::RenderGraph,
        compiled: &graph::CompiledGraph,
    ) {
        let dot = frame_graph.dump_dot(compiled);
        if let Err(error) = std::fs::write(GRAPH_DUMP_PATH, dot)
            && !self.dump_warned
        {
            mir_log::warn!(
                target: "wgpu",
                "RenderGraph dump 写入 {} 失败：{error}",
                GRAPH_DUMP_PATH
            );
            self.dump_warned = true;
        }
    }
}
