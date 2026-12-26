//! wgpu 后端实现：公共 API 与 Vulkan 共用同一套纯数据帧契约。
//!
//! wgpu 自身负责资源状态跟踪与同步，因此 RenderGraph 在本后端只用于
//! 图校验、pass 执行序与 DOT dump，不生成显式 barrier（见 ADR-0014）。

mod frame;
mod ibl;
mod init;
mod pipeline;
mod render;
mod resources;
mod shadow;
mod surface;
mod timing;

use wgpu::{
    Adapter, BindGroup, Buffer, Device, Instance, Queue, Surface, SurfaceConfiguration, Texture,
    TextureView,
};

use crate::frame::{LightData, ShadowData};
use crate::resource_table::SlotTable;

use frame::CameraFrameResources;
use ibl::IblResources;
use pipeline::PipelineResources;

pub(crate) use ibl::set_environment as set_environment_ibl;
use resources::{DefaultTextures, GpuMaterial, GpuMesh, GpuTexture};
use shadow::ShadowResources;
use timing::TimestampCapture;

/// M5 批次 D 的后处理渲染目标，随窗口尺寸重建。
// Texture 本体由对应 view 持有所有权；保留字段便于尺寸/字节统计与后续扩展。
#[allow(dead_code)]
pub(crate) struct PostTargets {
    pub(crate) ssao: Texture,
    pub(crate) ssao_view: TextureView,
    pub(crate) ssao_blur: Texture,
    pub(crate) ssao_blur_view: TextureView,
    pub(crate) bloom_mips: Vec<Texture>,
    pub(crate) bloom_mip_views: Vec<TextureView>,
    pub(crate) bloom_composite: Texture,
    pub(crate) bloom_composite_view: TextureView,
    pub(crate) bytes: u64,
}

/// wgpu 核心对象；`Instance` 必须比 `Surface` / `Device` 活得更久。
pub(crate) struct WgpuCore {
    /// 仅用于保证 Instance 比 Surface / Device 活得更久。
    #[allow(dead_code)]
    pub(crate) instance: Instance,
    pub(crate) adapter: Adapter,
    pub(crate) device: Device,
    pub(crate) queue: Queue,
    pub(crate) surface: Option<Surface<'static>>,
    pub(crate) config: Option<SurfaceConfiguration>,
    pub(crate) depth: Option<Texture>,
    pub(crate) depth_view: Option<TextureView>,
    pub(crate) depth_bytes: u64,
    /// M5 批次 C：几何 pass 的 HDR 渲染目标与 tonemap 采样绑定。
    pub(crate) hdr_texture: Option<Texture>,
    pub(crate) hdr_view: Option<TextureView>,
    pub(crate) hdr_bind_group: Option<BindGroup>,
    pub(crate) hdr_bytes: u64,
    /// M5 批次 D：后处理目标与逐 pass 的 UBO/bind group。
    pub(crate) post_targets: Option<PostTargets>,
    pub(crate) post_buffers: Vec<Buffer>,
    /// 与 post_buffers 对齐：各 pass 输入纹理尺寸，用于每帧写 UBO 的 texel。
    pub(crate) post_pass_sizes: Vec<(u32, u32)>,
    pub(crate) ssao_bind_group: Option<BindGroup>,
    pub(crate) ssao_blur_bind_group: Option<BindGroup>,
    pub(crate) bloom_down_bind_groups: Vec<BindGroup>,
    pub(crate) bloom_up_bind_groups: Vec<BindGroup>,
    pub(crate) bloom_levels: usize,
    pub(crate) pipeline: Option<PipelineResources>,
    pub(crate) camera_frames: Vec<CameraFrameResources>,
    pub(crate) frame_index: usize,
    pub(crate) meshes: SlotTable<GpuMesh>,
    pub(crate) materials: SlotTable<GpuMaterial>,
    pub(crate) textures: SlotTable<GpuTexture>,
    pub(crate) default_material: Option<GpuMaterial>,
    /// 无纹理材质的回退贴图（白 / 平面法线 / 白），M5 批次 B。
    pub(crate) default_textures: Option<DefaultTextures>,
    /// M5 批次 E：常驻 IBL 资源与 PBR set 3 bind group。
    pub(crate) ibl_resources: Option<IblResources>,
    /// M5 批次 F：常驻 CSM 资源与 PBR set 4 bind group。
    pub(crate) shadow_resources: Option<ShadowResources>,
    /// 本帧光照（M5 批次 B），由 `ActiveBackend::set_lights` 每帧同步。
    pub(crate) lights: Vec<LightData>,
    /// 本帧级联阴影（M5 批次 F），由 `ActiveBackend::set_shadows` 每帧同步。
    pub(crate) shadows: ShadowData,
    /// 渲染器主动请求的字节数（buffer/texture/UBO/诊断缓冲）；不等于驱动实际分配量。
    pub(crate) allocated: u64,
    /// 设备支持时间戳且 period 有效时才存在。
    pub(crate) timing: Option<TimestampCapture>,
    pub(crate) graph_dump: bool,
    pub(crate) dump_warned: bool,
    pub(crate) adapter_name: String,
    pub(crate) backend_name: String,
    pub(crate) surface_format: Option<String>,
    pub(crate) present_mode: Option<String>,
    pub(crate) swapchain_image_count: u32,
}

impl WgpuCore {
    pub(crate) fn device_name(&self) -> &str {
        &self.adapter_name
    }

    pub(crate) fn backend_name(&self) -> &str {
        &self.backend_name
    }

    pub(crate) fn has_surface(&self) -> bool {
        self.surface.is_some()
    }

    pub(crate) fn surface_format(&self) -> Option<&str> {
        self.surface_format.as_deref()
    }

    pub(crate) fn present_mode(&self) -> Option<&str> {
        self.present_mode.as_deref()
    }

    pub(crate) fn swapchain_image_count(&self) -> u32 {
        self.swapchain_image_count
    }

    pub(crate) fn set_graph_dump(&mut self, enabled: bool) {
        self.graph_dump = enabled;
    }

    /// 缓存本帧光照；具体 UBO 写入在 `render_frame` 中完成。
    pub(crate) fn set_lights(&mut self, lights: &[LightData]) {
        self.lights.clear();
        self.lights.extend_from_slice(lights);
    }

    /// 缓存本帧级联阴影；具体 UBO 写入在 `render_frame` 中完成。
    pub(crate) fn set_shadows(&mut self, shadows: &ShadowData) {
        self.shadows = *shadows;
    }

    /// 上一帧各 GPU pass 的耗时（毫秒）；不支持/未采集到时间戳时为空。
    pub(crate) fn last_pass_timings(&self) -> &[(String, f32)] {
        self.timing
            .as_ref()
            .map_or(&[], TimestampCapture::last_pass_timings)
    }

    pub(crate) fn allocated_bytes(&self) -> u64 {
        self.allocated
    }

    /// 窗口销毁前调用：等待在飞帧完成，使 SurfaceTexture 及时归还 acquire 信号量。
    pub(crate) fn wait_for_gpu(&self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }

    /// 释放全部依赖窗口/surface 的资源；保留设备与内容资源。
    ///
    /// 调用方（`RenderContext::release_window_surface`）已确保窗口仍有效且发出销毁回调。
    pub(crate) fn release_surface(&mut self) {
        self.wait_for_gpu();
        self.surface = None;
        self.config = None;

        self.depth_view = None;
        self.depth = None;
        if self.depth_bytes > 0 {
            self.track_free(self.depth_bytes);
            self.depth_bytes = 0;
        }

        self.hdr_view = None;
        self.hdr_texture = None;
        self.hdr_bind_group = None;
        if self.hdr_bytes > 0 {
            self.track_free(self.hdr_bytes);
            self.hdr_bytes = 0;
        }

        if let Some(targets) = self.post_targets.take() {
            self.track_free(targets.bytes);
        }
        self.post_buffers.clear();
        self.post_pass_sizes.clear();
        self.ssao_bind_group = None;
        self.ssao_blur_bind_group = None;
        self.bloom_down_bind_groups.clear();
        self.bloom_up_bind_groups.clear();
        self.bloom_levels = 0;

        self.surface_format = None;
        self.present_mode = None;
        self.swapchain_image_count = 0;
    }

    pub(crate) fn track_alloc(&mut self, bytes: u64) {
        self.allocated = self.allocated.saturating_add(bytes);
    }

    pub(crate) fn track_free(&mut self, bytes: u64) {
        self.allocated = self.allocated.saturating_sub(bytes);
    }
}
