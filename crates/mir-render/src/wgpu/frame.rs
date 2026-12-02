//! wgpu 每帧相机/光照 UBO 与 bind group（2 帧环形复用，同步由 wgpu 管理）。

use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindingResource, Buffer, BufferBinding,
    BufferDescriptor, BufferUsages,
};

use crate::frame::{
    CAMERA_UBO_SIZE, CameraFrame, LIGHTS_UBO_SIZE, LightData, MAX_FRAMES_IN_FLIGHT,
    lights_ubo_bytes, shadow_ubo_bytes,
};

use super::WgpuCore;

pub(crate) struct CameraFrameResources {
    pub(crate) buffer: Buffer,
    pub(crate) bind_group: BindGroup,
    /// set 2 光照 UBO（M5 批次 B）。
    pub(crate) light_buffer: Buffer,
    pub(crate) light_bind_group: BindGroup,
}

impl WgpuCore {
    pub(crate) fn init_frame_resources(&mut self) -> Result<(), String> {
        let (camera_bgl, lights_bgl) = {
            let resources = self
                .pipeline
                .as_ref()
                .ok_or_else(|| "管线尚未初始化".to_string())?;
            (resources.camera_bgl.clone(), resources.lights_bgl.clone())
        };
        for _ in 0..MAX_FRAMES_IN_FLIGHT {
            let buffer = self.device.create_buffer(&BufferDescriptor {
                label: Some("wgpu camera ubo"),
                size: CAMERA_UBO_SIZE,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = self.device.create_bind_group(&BindGroupDescriptor {
                label: Some("wgpu camera bind group"),
                layout: &camera_bgl,
                entries: &[BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::Buffer(BufferBinding {
                        buffer: &buffer,
                        offset: 0,
                        size: None,
                    }),
                }],
            });
            self.track_alloc(CAMERA_UBO_SIZE);

            let light_buffer = self.device.create_buffer(&BufferDescriptor {
                label: Some("wgpu lights ubo"),
                size: LIGHTS_UBO_SIZE as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let light_bind_group = self.device.create_bind_group(&BindGroupDescriptor {
                label: Some("wgpu lights bind group"),
                layout: &lights_bgl,
                entries: &[BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::Buffer(BufferBinding {
                        buffer: &light_buffer,
                        offset: 0,
                        size: None,
                    }),
                }],
            });
            self.track_alloc(LIGHTS_UBO_SIZE as u64);
            self.camera_frames.push(CameraFrameResources {
                buffer,
                bind_group,
                light_buffer,
                light_bind_group,
            });
        }
        Ok(())
    }

    /// 写入当前帧相机数据：view_proj（64 B）+ camera_position（16 B，含补齐）。
    pub(crate) fn write_camera(&mut self, camera: CameraFrame) {
        let mut data = [0.0_f32; 20];
        data[..16].copy_from_slice(&camera.view_proj.to_cols_array());
        data[16..19].copy_from_slice(&camera.camera_position);
        // SAFETY: f32 数组无填充，长度与 CAMERA_UBO_SIZE 一致。
        let bytes = unsafe {
            std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), CAMERA_UBO_SIZE as usize)
        };
        let buffer = &self.camera_frames[self.frame_index].buffer;
        self.queue.write_buffer(buffer, 0, bytes);
    }

    /// 写入当前帧光照 UBO（M5 批次 B）：count + 最多 8 个 64 B 光源记录。
    pub(crate) fn write_lights(&mut self, lights: &[LightData]) {
        let bytes = lights_ubo_bytes(lights);
        let buffer = &self.camera_frames[self.frame_index].light_buffer;
        self.queue.write_buffer(buffer, 0, &bytes);
    }

    /// 写入当前帧级联阴影 UBO（M5 批次 F）：4 × mat4 + splits + params。
    pub(crate) fn write_shadows(&mut self) {
        let bytes = shadow_ubo_bytes(&self.shadows);
        let buffer = self
            .shadow_resources
            .as_ref()
            .expect("CSM 资源未初始化")
            .ubo
            .clone();
        self.queue.write_buffer(&buffer, 0, &bytes);
    }
}
