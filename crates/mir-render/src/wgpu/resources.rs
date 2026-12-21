//! wgpu GPU 资源：网格 / 材质 / 纹理，世代句柄与 Vulkan 共用 `SlotTable`。

use wgpu::util::{BufferInitDescriptor, DeviceExt};
use wgpu::{
    AddressMode, BindGroup, BindGroupDescriptor, BindGroupEntry, BindingResource, Buffer,
    BufferBinding, BufferUsages, Extent3d, FilterMode, MipmapFilterMode, Origin3d, Sampler,
    SamplerDescriptor, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture, TextureAspect,
    TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
    TextureViewDescriptor,
};

use crate::frame::{CAMERA_UBO_SIZE, LIGHTS_UBO_SIZE};
use crate::material::{MAX_MATERIALS, MaterialData, MaterialHandle, material_data_bytes};
use crate::mesh::{MeshData, MeshHandle, indices_as_bytes, vertices_as_bytes};
use crate::texture::{ImageFormat, MAX_TEXTURES, TextureData, TextureHandle, mip_dimension};

use super::WgpuCore;

pub(crate) struct GpuMesh {
    pub(crate) vertex_buffer: Buffer,
    pub(crate) index_buffer: Buffer,
    pub(crate) index_count: u32,
    bytes: u64,
}

pub(crate) struct GpuMaterial {
    pub(crate) bind_group: BindGroup,
    #[allow(dead_code)] // 由 bind group 持有；保留 buffer 延长生命周期。
    buffer: Buffer,
    bytes: u64,
}

pub(crate) struct GpuTexture {
    view: TextureView,
    sampler: Sampler,
    #[allow(dead_code)] // 持有 Texture 本体，确保 view/sampler 引用的图像不被提前释放。
    texture: Texture,
    bytes: u64,
}

/// 无纹理材质回退用的三张 1×1 贴图（M5 批次 B）。
pub(crate) struct DefaultTextures {
    pub(crate) albedo: GpuTexture,
    pub(crate) normal: GpuTexture,
    pub(crate) metallic_roughness: GpuTexture,
}

/// 创建一张 1×1 常驻默认贴图，并从槽位表取出所有权交给 `DefaultTextures`。
fn take_default_texture(core: &mut WgpuCore, rgba: [u8; 4]) -> Result<GpuTexture, String> {
    let data = TextureData::from_rgba8(1, 1, rgba.to_vec())
        .map_err(|error| format!("默认纹理数据非法：{error}"))?;
    let handle = core.create_texture(&data)?;
    core.textures
        .remove(handle.index(), handle.generation())
        .ok_or_else(|| "默认纹理刚创建却无法从槽位表取出".to_string())
}

/// 解析材质纹理句柄：无效/过期句柄回退到对应的默认贴图。
fn resolve_texture<'a>(
    core: &'a WgpuCore,
    handle: TextureHandle,
    fallback: &'a GpuTexture,
) -> (&'a TextureView, &'a Sampler) {
    if handle != TextureHandle::INVALID
        && let Some(texture) = core.textures.get(handle.index(), handle.generation())
    {
        return (&texture.view, &texture.sampler);
    }
    (&fallback.view, &fallback.sampler)
}

/// [`ImageFormat`] → `wgpu::TextureFormat`（与 Vulkan 侧格式集合一一对应）。
pub(crate) fn wgpu_format(format: ImageFormat) -> TextureFormat {
    match format {
        ImageFormat::R8G8B8A8Unorm => TextureFormat::Rgba8Unorm,
        ImageFormat::R8G8B8A8Srgb => TextureFormat::Rgba8UnormSrgb,
        ImageFormat::B10G11R11Ufloat => TextureFormat::Rg11b10Ufloat,
        ImageFormat::R16G16B16A16Sfloat => TextureFormat::Rgba16Float,
        ImageFormat::R32Sfloat => TextureFormat::R32Float,
        ImageFormat::D32Sfloat => TextureFormat::Depth32Float,
    }
}

impl WgpuCore {
    pub(crate) fn create_mesh(&mut self, data: &MeshData) -> Result<MeshHandle, String> {
        if !data.is_valid() {
            return Err("网格数据无效：顶点/索引为空或索引越界".to_string());
        }
        let vertices = vertices_as_bytes(&data.vertices);
        let indices = indices_as_bytes(&data.indices);
        let vertex_buffer = self.device.create_buffer_init(&BufferInitDescriptor {
            label: Some("wgpu vertex buffer"),
            contents: vertices,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        });
        let index_buffer = self.device.create_buffer_init(&BufferInitDescriptor {
            label: Some("wgpu index buffer"),
            contents: indices,
            usage: BufferUsages::INDEX | BufferUsages::COPY_DST,
        });
        let bytes = (vertices.len() + indices.len()) as u64;
        self.track_alloc(bytes);
        let (index, generation) = self.meshes.insert(GpuMesh {
            vertex_buffer,
            index_buffer,
            index_count: data.indices.len() as u32,
            bytes,
        });
        Ok(MeshHandle::from_parts(index as u32, generation))
    }

    pub(crate) fn destroy_mesh(&mut self, handle: MeshHandle) -> bool {
        let Some(mesh) = self.meshes.remove(handle.index(), handle.generation()) else {
            return false;
        };
        self.track_free(mesh.bytes);
        true
    }

    /// 建三张 1×1 默认贴图（白 / 平面法线 / 白），供无纹理材质回退。
    ///
    /// 必须在 `create_default_material()` 之前调用：材质 bind group 需要采样它们。
    pub(crate) fn create_default_textures(&mut self) -> Result<(), String> {
        if self.default_textures.is_some() {
            return Ok(());
        }
        let albedo = take_default_texture(self, [255, 255, 255, 255])?;
        let normal = take_default_texture(self, [128, 128, 255, 255])?;
        let metallic_roughness = take_default_texture(self, [255, 255, 255, 255])?;
        self.default_textures = Some(DefaultTextures {
            albedo,
            normal,
            metallic_roughness,
        });
        Ok(())
    }

    pub(crate) fn create_material(
        &mut self,
        data: &MaterialData,
    ) -> Result<MaterialHandle, String> {
        if self.materials.len() >= MAX_MATERIALS && !self.materials.has_free() {
            return Err(format!("材质槽位已满（MAX_MATERIALS = {MAX_MATERIALS}）"));
        }
        let layout = self
            .pipeline
            .as_ref()
            .ok_or_else(|| "管线尚未初始化".to_string())?
            .material_bgl
            .clone();
        let bytes = material_data_bytes(data);
        let buffer = self.device.create_buffer_init(&BufferInitDescriptor {
            label: Some("wgpu material ubo"),
            contents: bytes,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        });
        let defaults = self
            .default_textures
            .as_ref()
            .ok_or_else(|| "默认纹理尚未创建".to_string())?;
        let (albedo_view, albedo_sampler) = resolve_texture(self, data.albedo, &defaults.albedo);
        let (normal_view, normal_sampler) = resolve_texture(self, data.normal, &defaults.normal);
        let (mr_view, mr_sampler) =
            resolve_texture(self, data.metallic_roughness, &defaults.metallic_roughness);
        let entries = vec![
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size: None,
                }),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::TextureView(albedo_view),
            },
            BindGroupEntry {
                binding: 2,
                resource: BindingResource::TextureView(normal_view),
            },
            BindGroupEntry {
                binding: 3,
                resource: BindingResource::TextureView(mr_view),
            },
            BindGroupEntry {
                binding: 4,
                resource: BindingResource::Sampler(albedo_sampler),
            },
            BindGroupEntry {
                binding: 5,
                resource: BindingResource::Sampler(normal_sampler),
            },
            BindGroupEntry {
                binding: 6,
                resource: BindingResource::Sampler(mr_sampler),
            },
        ];
        let bind_group = self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("wgpu material bind group"),
            layout: &layout,
            entries: &entries,
        });
        let size = bytes.len() as u64;
        self.track_alloc(size);
        let (index, generation) = self.materials.insert(GpuMaterial {
            bind_group,
            buffer,
            bytes: size,
        });
        Ok(MaterialHandle::from_parts(index as u32, generation))
    }

    pub(crate) fn create_default_material(&mut self) -> Result<(), String> {
        // init_pipeline 在 surface 格式变化时会重跑，材质 bind group 绑定的是旧 BGL，
        // 必须按新布局重建；先释放旧缓冲以维持 allocated_bytes 守恒。
        if let Some(old) = self.default_material.take() {
            self.track_free(old.bytes);
        }
        let handle = self.create_material(&MaterialData::default())?;
        self.default_material = Some(
            self.materials
                .remove(handle.index(), handle.generation())
                .expect("默认材质槽位刚创建"),
        );
        Ok(())
    }

    pub(crate) fn destroy_material(&mut self, handle: MaterialHandle) -> bool {
        let Some(material) = self.materials.remove(handle.index(), handle.generation()) else {
            return false;
        };
        self.track_free(material.bytes);
        true
    }

    pub(crate) fn create_texture(&mut self, data: &TextureData) -> Result<TextureHandle, String> {
        if !data.is_valid() {
            return Err("纹理数据无效：mip 布局越界或尺寸不匹配".to_string());
        }
        if self.textures.len() >= MAX_TEXTURES && !self.textures.has_free() {
            return Err(format!("纹理槽位已满（MAX_TEXTURES = {MAX_TEXTURES}）"));
        }
        let format = wgpu_format(data.format);
        let mip_levels = data.mip_levels();
        let texture = self.device.create_texture(&TextureDescriptor {
            label: Some("wgpu texture"),
            size: Extent3d {
                width: data.width,
                height: data.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_levels,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, mip) in data.mip_data.iter().enumerate() {
            let width = mip_dimension(data.width, level);
            let height = mip_dimension(data.height, level);
            self.queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: Origin3d::ZERO,
                    aspect: TextureAspect::All,
                },
                &data.bytes[mip.offset..mip.offset + mip.length],
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * data.format.bytes_per_texel() as u32),
                    rows_per_image: Some(height),
                },
                Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let view = texture.create_view(&TextureViewDescriptor::default());
        let sampler = self.device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            address_mode_w: AddressMode::Repeat,
            lod_max_clamp: mip_levels as f32,
            ..Default::default()
        });
        let bytes = data.bytes.len() as u64;
        self.track_alloc(bytes);
        let (index, generation) = self.textures.insert(GpuTexture {
            view,
            sampler,
            texture,
            bytes,
        });
        Ok(TextureHandle::from_parts(index as u32, generation))
    }

    pub(crate) fn destroy_texture(&mut self, handle: TextureHandle) -> bool {
        let Some(texture) = self.textures.remove(handle.index(), handle.generation()) else {
            return false;
        };
        self.track_free(texture.bytes);
        true
    }
}

impl Drop for WgpuCore {
    fn drop(&mut self) {
        // 先销毁 surface，再让 device/queue 随字段析构；避免交换链后于设备释放。
        self.surface = None;
        // wgpu 句柄由 Arc 管理，显式 drain 只为维持 allocated 计数语义并尽早释放资源。
        let meshes: Vec<GpuMesh> = self.meshes.drain();
        for mesh in meshes {
            self.track_free(mesh.bytes);
        }
        let materials: Vec<GpuMaterial> = self.materials.drain();
        for material in materials {
            self.track_free(material.bytes);
        }
        let textures: Vec<GpuTexture> = self.textures.drain();
        for texture in textures {
            self.track_free(texture.bytes);
        }
        if let Some(material) = self.default_material.take() {
            self.track_free(material.bytes);
        }
        if let Some(defaults) = self.default_textures.take() {
            self.track_free(defaults.albedo.bytes);
            self.track_free(defaults.normal.bytes);
            self.track_free(defaults.metallic_roughness.bytes);
        }
        if let Some(ibl) = self.ibl_resources.take() {
            self.track_free(ibl.bytes);
        }
        if let Some(shadow) = self.shadow_resources.take() {
            self.track_free(shadow.bytes);
        }
        let frame_count = self.camera_frames.len() as u64;
        self.camera_frames.clear();
        self.track_free((CAMERA_UBO_SIZE + LIGHTS_UBO_SIZE as u64) * frame_count);
        if self.depth_bytes > 0 {
            self.track_free(self.depth_bytes);
            self.depth_bytes = 0;
        }
        if self.hdr_bytes > 0 {
            self.track_free(self.hdr_bytes);
            self.hdr_bytes = 0;
        }
        if let Some(timing) = &self.timing {
            self.track_free(timing.allocated_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_mapping_is_complete() {
        assert_eq!(
            wgpu_format(ImageFormat::R8G8B8A8Unorm),
            TextureFormat::Rgba8Unorm
        );
        assert_eq!(
            wgpu_format(ImageFormat::R8G8B8A8Srgb),
            TextureFormat::Rgba8UnormSrgb
        );
        assert_eq!(
            wgpu_format(ImageFormat::B10G11R11Ufloat),
            TextureFormat::Rg11b10Ufloat
        );
        assert_eq!(
            wgpu_format(ImageFormat::D32Sfloat),
            TextureFormat::Depth32Float
        );
    }
}
