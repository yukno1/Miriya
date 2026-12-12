//! 场景侧物理组件：只描述刚体/碰撞体配置与运行时句柄，不实现求解器。

use mir_math::{Quat, Transform, Vec3};
use mir_physics::{BodyId, BodyKind, ColliderDesc, ColliderId, ColliderShape, RigidBodyDesc};
use serde::{Deserialize, Serialize};

/// 快照中的刚体类型（镜像 [`BodyKind`]，避免物理 crate 依赖 serde）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PhysicsBodyKind {
    Static,
    Kinematic,
    #[default]
    Dynamic,
}

impl From<BodyKind> for PhysicsBodyKind {
    fn from(kind: BodyKind) -> Self {
        match kind {
            BodyKind::Static => Self::Static,
            BodyKind::Kinematic => Self::Kinematic,
            BodyKind::Dynamic => Self::Dynamic,
        }
    }
}

impl From<PhysicsBodyKind> for BodyKind {
    fn from(kind: PhysicsBodyKind) -> Self {
        match kind {
            PhysicsBodyKind::Static => Self::Static,
            PhysicsBodyKind::Kinematic => Self::Kinematic,
            PhysicsBodyKind::Dynamic => Self::Dynamic,
        }
    }
}

/// 快照中的碰撞体形状（镜像 [`ColliderShape`]）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PhysicsColliderShape {
    Sphere { radius: f32 },
    Box { half_extents: Vec3 },
    Capsule { half_height: f32, radius: f32 },
}

impl From<PhysicsColliderShape> for ColliderShape {
    fn from(shape: PhysicsColliderShape) -> Self {
        match shape {
            PhysicsColliderShape::Sphere { radius } => Self::Sphere { radius },
            PhysicsColliderShape::Box { half_extents } => Self::Box { half_extents },
            PhysicsColliderShape::Capsule {
                half_height,
                radius,
            } => Self::Capsule {
                half_height,
                radius,
            },
        }
    }
}

/// 单个碰撞体的可序列化配置。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PhysicsColliderConfig {
    pub shape: PhysicsColliderShape,
    pub offset: Vec3,
    pub rotation: Quat,
    pub sensor: bool,
}

impl Default for PhysicsColliderConfig {
    fn default() -> Self {
        Self {
            shape: PhysicsColliderShape::Sphere { radius: 1.0 },
            offset: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            sensor: false,
        }
    }
}

impl From<PhysicsColliderConfig> for ColliderDesc {
    fn from(config: PhysicsColliderConfig) -> Self {
        Self {
            shape: config.shape.into(),
            offset: config.offset,
            rotation: config.rotation,
            sensor: config.sensor,
        }
    }
}

/// 刚体的可序列化配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhysicsBodyConfig {
    pub kind: PhysicsBodyKind,
    pub linear_velocity: Vec3,
    pub angular_velocity: Vec3,
    pub colliders: Vec<PhysicsColliderConfig>,
}

impl Default for PhysicsBodyConfig {
    fn default() -> Self {
        Self {
            kind: PhysicsBodyKind::default(),
            linear_velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
            colliders: Vec::new(),
        }
    }
}

impl PhysicsBodyConfig {
    /// 用 Actor 的世界变换构造后端刚体描述。
    pub fn rigid_body_desc(&self, world: &Transform) -> RigidBodyDesc {
        RigidBodyDesc {
            kind: self.kind.into(),
            position: world.position,
            rotation: world.rotation,
            linear_velocity: self.linear_velocity,
            angular_velocity: self.angular_velocity,
        }
    }
}

/// 场景快照中保存的物理配置；句柄不参与序列化。
pub type PhysicsBodySnapshot = PhysicsBodyConfig;

/// Actor 上的物理组件：配置 + 运行时句柄。
#[derive(Debug, Clone, PartialEq)]
pub struct PhysicsBody {
    pub config: PhysicsBodyConfig,
    body: Option<BodyId>,
    colliders: Vec<Option<ColliderId>>,
    applied: Option<PhysicsBodyConfig>,
}

impl PhysicsBody {
    /// 用配置创建尚未附加到运行时的组件。
    pub fn new(config: PhysicsBodyConfig) -> Self {
        Self {
            config,
            body: None,
            colliders: Vec::new(),
            applied: None,
        }
    }

    /// 已附加的刚体句柄。
    pub fn body(&self) -> Option<BodyId> {
        self.body
    }

    /// 指定下标的碰撞体句柄。
    pub fn collider(&self, index: usize) -> Option<ColliderId> {
        self.colliders.get(index).copied().flatten()
    }

    pub(crate) fn applied_config(&self) -> Option<&PhysicsBodyConfig> {
        self.applied.as_ref()
    }

    pub(crate) fn collider_handles(&self) -> Vec<Option<ColliderId>> {
        self.colliders.clone()
    }

    pub(crate) fn set_handles(&mut self, body: BodyId, colliders: Vec<ColliderId>) {
        self.body = Some(body);
        self.colliders = colliders.into_iter().map(Some).collect();
    }

    pub(crate) fn set_runtime_state(
        &mut self,
        body: Option<BodyId>,
        colliders: Vec<Option<ColliderId>>,
        applied: Option<PhysicsBodyConfig>,
    ) {
        self.body = body;
        self.colliders = colliders;
        self.applied = applied;
    }

    pub(crate) fn mark_applied(&mut self, config: PhysicsBodyConfig) {
        self.applied = Some(config);
    }
}

/// 一次场景→物理同步的统计结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PhysicsSyncReport {
    /// 新建的刚体数量。
    pub attached: usize,
    /// 删除的刚体数量。
    pub removed: usize,
    /// 因配置变化重建的碰撞体组数。
    pub rebuilt: usize,
    /// 从物理回写到场景的动态刚体数量。
    pub pulled: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_converts_to_backend_descriptors_with_world_transform() {
        let world = Transform::new(
            Vec3::new(100.0, 0.0, 0.0),
            Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            Vec3::ONE,
        );
        let config = PhysicsBodyConfig {
            kind: PhysicsBodyKind::Kinematic,
            linear_velocity: Vec3::new(10.0, 0.0, 0.0),
            colliders: vec![PhysicsColliderConfig {
                shape: PhysicsColliderShape::Box {
                    half_extents: Vec3::splat(5.0),
                },
                offset: Vec3::new(1.0, 2.0, 3.0),
                ..Default::default()
            }],
            ..Default::default()
        };

        let body = config.rigid_body_desc(&world);
        assert_eq!(body.kind, BodyKind::Kinematic);
        assert_eq!(body.position, world.position);
        assert_eq!(body.rotation, world.rotation);
        assert_eq!(body.linear_velocity, Vec3::new(10.0, 0.0, 0.0));

        let collider: ColliderDesc = config.colliders[0].into();
        assert_eq!(collider.offset, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(
            collider.shape,
            ColliderShape::Box {
                half_extents: Vec3::splat(5.0)
            }
        );
    }
}
