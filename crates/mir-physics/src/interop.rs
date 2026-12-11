//! 引擎坐标 ↔ 物理后端坐标的显式转换（ADR-0003 / ADR-0008）。
//!
//! `PhysicsBackend` 契约本身要求后端直接使用引擎约定（厘米、Z-up、左手系、X 前/Y 右）。
//! 常见物理后端使用 Y-up 右手系时，后端作者应在自己的适配器里显式调用本模块的助手，
//! 而不是让运行时静默翻转坐标。所有转换只发生在这里，业务代码不得手写轴交换。

use std::f32::consts::FRAC_PI_2;

use mir_math::{Quat, Vec3};

use crate::backend::{BodyTransform, Ray};

/// 引擎 Z-up 左手系 → 后端 Y-up 右手系（仅旋转，不改单位）。
///
/// 映射：`(x, y, z) -> (x, z, -y)`，即围绕 X 轴旋转 -90°。
#[inline]
pub fn runtime_to_backend_vec3(v: Vec3) -> Vec3 {
    Vec3::new(v.x, v.z, -v.y)
}

/// 后端 Y-up 右手系 → 引擎 Z-up 左手系（仅旋转，不改单位）。
#[inline]
pub fn backend_to_runtime_vec3(v: Vec3) -> Vec3 {
    Vec3::new(v.x, -v.z, v.y)
}

/// 方向向量（法线、射线方向）转换，并保持单位长度。
#[inline]
pub fn runtime_to_backend_direction(v: Vec3) -> Vec3 {
    runtime_to_backend_vec3(v).normalized()
}

/// 方向向量反向转换，并保持单位长度。
#[inline]
pub fn backend_to_runtime_direction(v: Vec3) -> Vec3 {
    backend_to_runtime_vec3(v).normalized()
}

/// 旋转转换：用同一基变换矩阵对四元数做共轭。
#[inline]
pub fn runtime_to_backend_quat(q: Quat) -> Quat {
    let basis = Quat::from_rotation_x(-FRAC_PI_2);
    basis * q * basis.conjugate()
}

/// 旋转反向转换。
#[inline]
pub fn backend_to_runtime_quat(q: Quat) -> Quat {
    let basis = Quat::from_rotation_x(-FRAC_PI_2).conjugate();
    basis * q * basis.conjugate()
}

/// 刚体变换转换到后端约定。
#[inline]
pub fn runtime_to_backend_transform(transform: BodyTransform) -> BodyTransform {
    BodyTransform {
        position: runtime_to_backend_vec3(transform.position),
        rotation: runtime_to_backend_quat(transform.rotation),
    }
}

/// 刚体变换从后端约定转回引擎约定。
#[inline]
pub fn backend_to_runtime_transform(transform: BodyTransform) -> BodyTransform {
    BodyTransform {
        position: backend_to_runtime_vec3(transform.position),
        rotation: backend_to_runtime_quat(transform.rotation),
    }
}

/// 射线转换到后端约定。
#[inline]
pub fn runtime_to_backend_ray(ray: Ray) -> Ray {
    Ray {
        origin: runtime_to_backend_vec3(ray.origin),
        direction: runtime_to_backend_direction(ray.direction),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_vec_close(actual: Vec3, expected: Vec3) {
        assert!((actual.x - expected.x).abs() < 1e-5);
        assert!((actual.y - expected.y).abs() < 1e-5);
        assert!((actual.z - expected.z).abs() < 1e-5);
    }

    #[test]
    fn vector_axes_map_and_roundtrip() {
        assert_eq!(runtime_to_backend_vec3(Vec3::X), Vec3::X);
        assert_eq!(runtime_to_backend_vec3(Vec3::Y), -Vec3::Z);
        assert_eq!(runtime_to_backend_vec3(Vec3::Z), Vec3::Y);

        let v = Vec3::new(12.0, -34.0, 56.0);
        assert_eq!(backend_to_runtime_vec3(runtime_to_backend_vec3(v)), v);
    }

    #[test]
    fn direction_keeps_unit_length() {
        let mapped = runtime_to_backend_direction(Vec3::new(3.0, 4.0, 0.0));
        assert!((mapped.length() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn rotation_conjugation_maps_axes() {
        // 引擎绕 Z 轴 90°：X → Y。映射后引擎 Y = 后端 -Z，所以后端 X → -Z。
        let q = runtime_to_backend_quat(Quat::from_rotation_z(FRAC_PI_2));
        assert_vec_close(q * Vec3::X, -Vec3::Z);

        let original = Quat::from_axis_angle(Vec3::new(1.0, 2.0, 3.0).normalized(), 0.7);
        let roundtrip = backend_to_runtime_quat(runtime_to_backend_quat(original));
        assert_vec_close(roundtrip * Vec3::X, original * Vec3::X);
    }

    #[test]
    fn transform_and_ray_use_same_mapping() {
        let transform = BodyTransform {
            position: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::from_rotation_z(FRAC_PI_2),
        };
        let mapped = runtime_to_backend_transform(transform);
        assert_eq!(mapped.position, Vec3::new(1.0, 3.0, -2.0));
        assert_vec_close(mapped.rotation * Vec3::X, -Vec3::Z);
        assert_eq!(
            backend_to_runtime_transform(mapped).position,
            transform.position
        );

        let ray = Ray {
            origin: Vec3::new(4.0, 5.0, 6.0),
            direction: Vec3::new(0.0, 0.0, 1.0),
        };
        assert_eq!(
            runtime_to_backend_ray(ray).origin,
            Vec3::new(4.0, 6.0, -5.0)
        );
    }
}
