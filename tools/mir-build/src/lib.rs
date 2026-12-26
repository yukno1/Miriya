//! Cook：校验源资产并封装为版本化 `.miasset`（M4）。

#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use mir_asset::AssetError;
use mir_asset::importer::{self, ImportReport};

/// 单次 cook 的结果。
#[derive(Debug, Default)]
pub struct CookReport {
    pub cooked: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
}

impl CookReport {
    /// 是否全部成功。
    pub fn is_ok(&self) -> bool {
        self.failed.is_empty()
    }
}

fn is_glb(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("glb"))
}

fn write_cooked(output: &Path, bytes: &[u8]) -> Result<PathBuf> {
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("创建输出目录失败：{}", parent.display()))?;
    }
    let cooked =
        mir_asset::encode(bytes).map_err(|error: AssetError| anyhow!(error.to_string()))?;
    fs::write(output, cooked).with_context(|| format!("写入资产失败：{}", output.display()))?;
    Ok(output.to_path_buf())
}

/// 把单个源资产封装为一份或多份 `.miasset`，返回全部输出路径。
///
/// GLB 按演示约定拆成 mesh/material/albedo 三份（albedo 缺失时只有前两份）；
/// 其他源资产保持单输出。
pub fn cook_file_outputs(
    input: &Path,
    source_root: &Path,
    output_root: &Path,
) -> Result<Vec<PathBuf>> {
    let bytes = fs::read(input).with_context(|| format!("读取源资产失败：{}", input.display()))?;
    let type_tag =
        importer::type_tag_from_path(input).map_err(|error| anyhow!(error.to_string()))?;
    let mut report = ImportReport {
        source: input.to_path_buf(),
        type_tag: type_tag.to_string(),
        bytes: bytes.len(),
        ..ImportReport::default()
    };
    // 先按目标类型完整解析一次，损坏源资产不进入包体。
    importer::import_by_tag(type_tag, &bytes, input, &mut report)
        .map_err(|error| anyhow!(error.to_string()))?;

    let relative = input
        .strip_prefix(source_root)
        .unwrap_or_else(|_| Path::new(input.file_name().unwrap_or_default()));
    let base = output_root.join(relative);
    if !is_glb(input) {
        return Ok(vec![write_cooked(&base.with_extension("miasset"), &bytes)?]);
    }

    importer::import_by_tag("material", &bytes, input, &mut report)
        .map_err(|error| anyhow!(error.to_string()))?;
    let albedo = importer::gltf::extract_first_base_color_png(&bytes)
        .map_err(|error| anyhow!(error.to_string()))?;
    if albedo.is_none() {
        report
            .warnings
            .push("GLB 未包含内嵌 base-color 纹理，跳过 albedo 输出".to_string());
    }

    let mut outputs = vec![
        write_cooked(&base.with_extension("miasset"), &bytes)?,
        write_cooked(&base.with_extension("material.miasset"), &bytes)?,
    ];
    if let Some(png) = albedo {
        outputs.push(write_cooked(&base.with_extension("albedo.miasset"), &png)?);
    }
    Ok(outputs)
}

/// 把单个源资产封装为 `.miasset`；GLB 时返回第一份（mesh）输出。
pub fn cook_file(input: &Path, source_root: &Path, output_root: &Path) -> Result<PathBuf> {
    let outputs = cook_file_outputs(input, source_root, output_root)?;
    outputs
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("cook 未产生任何输出"))
}

/// 递归 cook 目录；每个失败资产单独记录，不中断整体。
pub fn cook_dir(source_root: &Path, output_root: &Path) -> Result<CookReport> {
    fs::create_dir_all(output_root)
        .with_context(|| format!("创建输出目录失败：{}", output_root.display()))?;
    let mut report = CookReport::default();
    let mut stack = vec![source_root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let entries = fs::read_dir(&directory)
            .with_context(|| format!("读取目录失败：{}", directory.display()))?;
        for entry in entries {
            let path = entry
                .with_context(|| format!("读取目录项失败：{}", directory.display()))?
                .path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("miasset"))
            {
                continue;
            }
            match cook_file_outputs(&path, source_root, output_root) {
                Ok(outputs) => report.cooked.extend(outputs),
                Err(error) => report.failed.push((path, format!("{error:#}"))),
            }
        }
    }
    report.cooked.sort();
    Ok(report)
}

/// 生成 1 秒 440 Hz 的 16-bit PCM WAV（仅用于示例 fixture）。
#[cfg(test)]
fn sample_wav() -> Vec<u8> {
    let sample_rate = 8000u32;
    let samples: Vec<i16> = (0..sample_rate)
        .map(|index| {
            let phase = 2.0 * std::f64::consts::PI * 440.0 * index as f64 / sample_rate as f64;
            (phase.sin() * 12000.0) as i16
        })
        .collect();
    let data_len = samples.len() * 2;
    let mut bytes = Vec::with_capacity(44 + data_len);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(data_len as u32).to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const CUBE_POSITIONS: [[f32; 3]; 24] = [
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
        [1.0, -1.0, -1.0],
        [-1.0, -1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [1.0, 1.0, -1.0],
        [1.0, -1.0, 1.0],
        [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0],
        [1.0, 1.0, 1.0],
        [-1.0, -1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [-1.0, 1.0, 1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
        [1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, -1.0, 1.0],
        [-1.0, -1.0, 1.0],
    ];
    const CUBE_NORMALS: [[f32; 3]; 24] = [
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
        [0.0, 0.0, -1.0],
        [0.0, 0.0, -1.0],
        [0.0, 0.0, -1.0],
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, -1.0, 0.0],
    ];
    const CUBE_INDICES: [u16; 36] = [
        0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 8, 9, 10, 8, 10, 11, 12, 13, 14, 12, 14, 15, 16, 17,
        18, 16, 18, 19, 20, 21, 22, 20, 22, 23,
    ];

    fn push_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn pad4(bytes: &mut Vec<u8>, pad: u8) {
        while bytes.len() % 4 != 0 {
            bytes.push(pad);
        }
    }

    fn demo_albedo_png() -> Vec<u8> {
        let mut rgba = image::RgbaImage::new(8, 8);
        for y in 0..8 {
            for x in 0..8 {
                let warm = (x + y) % 2 == 0;
                let color = if warm {
                    [230, 180, 90, 255]
                } else {
                    [70, 110, 150, 255]
                };
                rgba.put_pixel(x, y, image::Rgba(color));
            }
        }
        let mut encoded = Vec::new();
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut Cursor::new(&mut encoded), image::ImageFormat::Png)
            .expect("PNG 编码失败");
        encoded
    }

    fn demo_glb_bytes() -> Vec<u8> {
        let png = demo_albedo_png();
        let mut bin = Vec::new();
        for position in CUBE_POSITIONS {
            for value in position {
                bin.extend_from_slice(&value.to_le_bytes());
            }
        }
        for normal in CUBE_NORMALS {
            for value in normal {
                bin.extend_from_slice(&value.to_le_bytes());
            }
        }
        for index in CUBE_INDICES {
            bin.extend_from_slice(&index.to_le_bytes());
        }
        let image_offset = bin.len() as u32;
        bin.extend_from_slice(&png);
        pad4(&mut bin, 0);

        let json = format!(
            r#"{{
  "asset": {{ "version": "2.0", "generator": "Miriya demo fixture" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "mesh": 0, "name": "demo-scene" }}],
  "meshes": [{{ "primitives": [{{ "attributes": {{ "POSITION": 0, "NORMAL": 1 }}, "indices": 2, "material": 0 }}] }}],
  "materials": [{{
    "pbrMetallicRoughness": {{
      "baseColorFactor": [0.9, 0.85, 0.75, 1.0],
      "baseColorTexture": {{ "index": 0 }},
      "metallicFactor": 0.25,
      "roughnessFactor": 0.35
    }}
  }}],
  "textures": [{{ "source": 0, "sampler": 0 }}],
  "images": [{{ "bufferView": 3, "mimeType": "image/png", "name": "demo-albedo" }}],
  "samplers": [{{ "magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497 }}],
  "buffers": [{{ "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": 0, "byteLength": 288, "target": 34962 }},
    {{ "buffer": 0, "byteOffset": 288, "byteLength": 288, "target": 34962 }},
    {{ "buffer": 0, "byteOffset": 576, "byteLength": 72, "target": 34963 }},
    {{ "buffer": 0, "byteOffset": {}, "byteLength": {} }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 24, "type": "VEC3", "min": [-1.0, -1.0, -1.0], "max": [1.0, 1.0, 1.0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 24, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5123, "count": 36, "type": "SCALAR" }}
  ]
}}"#,
            bin.len(),
            image_offset,
            png.len()
        );
        let mut json = json.into_bytes();
        pad4(&mut json, b' ');

        let total = 12 + 8 + json.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total);
        push_u32(&mut glb, 0x4654_6c67);
        push_u32(&mut glb, 2);
        push_u32(&mut glb, total as u32);
        push_u32(&mut glb, json.len() as u32);
        push_u32(&mut glb, 0x4e4f_534a);
        glb.extend_from_slice(&json);
        push_u32(&mut glb, bin.len() as u32);
        push_u32(&mut glb, 0x004e_4942);
        glb.extend_from_slice(&bin);
        glb
    }

    #[test]
    #[ignore = "只在生成示例 fixture 时运行"]
    fn generate_demo_wav_fixture() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let output = workspace.join("assets/fixtures/tone.wav");
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        fs::write(&output, sample_wav()).unwrap();
        println!("已生成 {}", output.display());
    }

    #[test]
    #[ignore = "只在生成示例 fixture 时运行"]
    fn generate_demo_glb_fixture() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let output = workspace.join("assets/fixtures/demo_scene.glb");
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        let bytes = demo_glb_bytes();
        mir_asset::importer::import_by_tag(
            "mesh",
            &bytes,
            Path::new("demo_scene.glb"),
            &mut ImportReport::default(),
        )
        .expect("生成的 GLB 必须能被网格导入器解析");
        mir_asset::importer::gltf::extract_first_base_color_image(&bytes)
            .expect("生成的 GLB 必须能提取纹理")
            .expect("生成的 GLB 必须包含内嵌 base-color 纹理");
        fs::write(&output, bytes).unwrap();
        println!("已生成 {}", output.display());
    }

    #[test]
    fn cook_glb_emits_mesh_material_and_albedo() {
        use mir_asset::NativeAsset;

        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let source = workspace.join("assets/fixtures/demo_scene.glb");
        let source_root = workspace.join("assets/fixtures");
        let output_root = workspace.join("target/cook-glb-test");
        let outputs = cook_file_outputs(&source, &source_root, &output_root).unwrap();
        assert_eq!(outputs.len(), 3);

        for (tag, output) in ["mesh", "material", "image"].into_iter().zip(outputs) {
            let payload = mir_asset::decode(&fs::read(&output).unwrap()).unwrap();
            let native =
                importer::import_by_tag(tag, &payload, &source, &mut ImportReport::default())
                    .unwrap();
            match tag {
                "mesh" => assert!(matches!(native, NativeAsset::Mesh(_))),
                "material" => assert!(matches!(native, NativeAsset::Material(_))),
                "image" => assert!(matches!(native, NativeAsset::Image(_))),
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn cook_dir_reports_invalid_source() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let source = workspace.join("target/cook-test-source");
        let output = workspace.join("target/cook-test-output");
        let _ = fs::remove_dir_all(&source);
        let _ = fs::remove_dir_all(&output);
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("bad.wav"), b"not wav").unwrap();
        let report = cook_dir(&source, &output).unwrap();
        assert!(!report.is_ok());
        assert_eq!(report.failed.len(), 1);
    }
}
