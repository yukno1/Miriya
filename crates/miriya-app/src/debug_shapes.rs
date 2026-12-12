//! 把物理调试形状转换成渲染层可提交的纯数据；不接触 GPU、不新增图形 API。

use std::f32::consts::PI;

use miriya_engine::math::{Mat4, Quat, Vec3};
use miriya_engine::physics::{DebugColor, DebugShape};
use miriya_engine::render::InstanceData;

/// 每帧最多提交的调试形状数，避免 draw call 与 RenderGraph 图节点膨胀。
pub const MAX_DEBUG_SHAPES: usize = 256;

/// 线段用细长立方体近似时的边长（厘米）。
const LINE_THICKNESS_CM: f32 = 2.0;
/// 短于此长度的线段视为退化，直接跳过。
const MIN_LINE_LENGTH_CM: f32 = 0.001;

/// 调试形状使用的常驻网格种类；由 `main.rs` 映射到实际 `MeshHandle`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugMesh {
    Cube,
    Sphere,
}

fn tint(color: DebugColor) -> [f32; 4] {
    [
        f32::from(color.r) / 255.0,
        f32::from(color.g) / 255.0,
        f32::from(color.b) / 255.0,
        f32::from(color.a) / 255.0,
    ]
}

/// 绕任意轴把局部 `+Z` 对齐到 `direction`；平行/反向方向单独处理。
fn align_z(direction: Vec3) -> Quat {
    let length = direction.length();
    if !length.is_finite() || length <= f32::EPSILON {
        return Quat::IDENTITY;
    }
    let forward = direction / length;
    let axis = Vec3::Z.cross(forward);
    let cos = (Vec3::Z.dot(forward)).clamp(-1.0, 1.0);
    if axis.length_sq() <= f32::EPSILON {
        if cos >= 0.0 {
            Quat::IDENTITY
        } else {
            Quat::from_axis_angle(Vec3::X, PI)
        }
    } else {
        Quat::from_axis_angle(axis.normalized(), cos.acos())
    }
}

/// 把一个后端上报的调试形状转换为渲染数据。
///
/// 坐标已经是引擎约定（厘米 / Z-up / 左手系），这里不再做物理 interop 转换。
/// 零长度或非法线段返回 `None`，调用方应跳过。
pub fn instance_for(shape: &DebugShape) -> Option<(DebugMesh, InstanceData)> {
    match *shape {
        DebugShape::Line { from, to, color } => {
            let delta = to - from;
            let length = delta.length();
            if !length.is_finite() || length < MIN_LINE_LENGTH_CM {
                return None;
            }
            Some((
                DebugMesh::Cube,
                InstanceData {
                    model: Mat4::from_trs(
                        (from + to) * 0.5,
                        align_z(delta),
                        Vec3::new(LINE_THICKNESS_CM, LINE_THICKNESS_CM, length),
                    ),
                    tint: tint(color),
                },
            ))
        }
        DebugShape::Box {
            center,
            half_extents,
            rotation,
            color,
        } => Some((
            DebugMesh::Cube,
            InstanceData {
                model: Mat4::from_trs(center, rotation, half_extents * 2.0),
                tint: tint(color),
            },
        )),
        DebugShape::Sphere {
            center,
            radius,
            color,
        } => Some((
            DebugMesh::Sphere,
            InstanceData {
                model: Mat4::from_trs(center, Quat::IDENTITY, Vec3::splat(radius)),
                tint: tint(color),
            },
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color() -> DebugColor {
        DebugColor {
            r: 255,
            g: 128,
            b: 0,
            a: 255,
        }
    }

    fn assert_vec_close(actual: Vec3, expected: Vec3) {
        assert!(
            actual.distance(expected) < 1e-3,
            "期望 {expected:?}，实际 {actual:?}"
        );
    }

    #[test]
    fn box_uses_cube_and_doubles_half_extents() {
        let (mesh, instance) = instance_for(&DebugShape::Box {
            center: Vec3::new(10.0, 20.0, 30.0),
            half_extents: Vec3::new(2.0, 3.0, 4.0),
            rotation: Quat::IDENTITY,
            color: color(),
        })
        .expect("box 调试形状应可转换");
        assert_eq!(mesh, DebugMesh::Cube);
        assert_vec_close(
            instance.model.transform_point(Vec3::ZERO),
            Vec3::new(10.0, 20.0, 30.0),
        );
        assert_vec_close(
            instance.model.transform_point(Vec3::new(0.5, 0.0, 0.0)),
            Vec3::new(12.0, 20.0, 30.0),
        );
        assert_vec_close(
            instance.model.transform_point(Vec3::new(0.0, 0.0, 0.5)),
            Vec3::new(10.0, 20.0, 34.0),
        );
    }

    #[test]
    fn sphere_uses_unit_sphere_scaled_by_radius() {
        let (mesh, instance) = instance_for(&DebugShape::Sphere {
            center: Vec3::new(1.0, 2.0, 3.0),
            radius: 5.0,
            color: color(),
        })
        .expect("sphere 调试形状应可转换");
        assert_eq!(mesh, DebugMesh::Sphere);
        assert_vec_close(
            instance.model.transform_point(Vec3::X),
            Vec3::new(6.0, 2.0, 3.0),
        );
    }

    #[test]
    fn line_approximates_with_thin_cube_aligned_to_segment() {
        let from = Vec3::new(0.0, 0.0, 0.0);
        let to = Vec3::new(0.0, 0.0, 8.0);
        let (mesh, instance) = instance_for(&DebugShape::Line {
            from,
            to,
            color: color(),
        })
        .expect("line 调试形状应可转换");
        assert_eq!(mesh, DebugMesh::Cube);
        assert_vec_close(
            instance.model.transform_point(Vec3::new(0.0, 0.0, -0.5)),
            from,
        );
        assert_vec_close(instance.model.transform_point(Vec3::new(0.0, 0.0, 0.5)), to);
    }

    #[test]
    fn color_channels_become_01_tint() {
        let (_, instance) = instance_for(&DebugShape::Sphere {
            center: Vec3::ZERO,
            radius: 1.0,
            color: color(),
        })
        .expect("sphere 调试形状应可转换");
        assert!((instance.tint[0] - 1.0).abs() < 1e-6);
        assert!((instance.tint[1] - 128.0 / 255.0).abs() < 1e-6);
        assert!((instance.tint[2] - 0.0).abs() < 1e-6);
        assert!((instance.tint[3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn degenerate_line_is_skipped() {
        assert!(
            instance_for(&DebugShape::Line {
                from: Vec3::ZERO,
                to: Vec3::ZERO,
                color: color(),
            })
            .is_none()
        );
    }

    #[test]
    fn frame_cap_is_bounded() {
        assert_eq!(MAX_DEBUG_SHAPES, 256);
    }
}
