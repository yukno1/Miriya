//! M6 批次 D：外部物理后端接入活示例（dev-only，不进入生产 crate）。
//!
//! `YUpAdapterBackend` 委托 `NullPhysicsBackend`，只在边界用 `mir_physics::interop`
//! 显式转换坐标：展示接入方式与插件注入闭环，不实现任何求解逻辑。

use std::f32::consts::FRAC_PI_2;

use mir_math::{Quat, Vec3};
use mir_physics::interop::{
    backend_to_runtime_direction, backend_to_runtime_quat, backend_to_runtime_vec3,
    runtime_to_backend_direction, runtime_to_backend_quat, runtime_to_backend_ray,
    runtime_to_backend_vec3,
};
use mir_physics::{
    BodyId, BodyTransform, ColliderDesc, ColliderId, ColliderShape, ContactPair, DebugColor,
    DebugShape, FixedStep, NullPhysicsBackend, OverlapHit, PhysicsBackend, PhysicsError,
    PhysicsPlugin, PhysicsRuntime, Ray, RayHit, RigidBodyDesc, SweepHit, assert_backend_contract,
};

/// 四元数基变换对 identity 做保真：避免浮点乘法让 identity 变成 `0.9999999`，
/// 契约自检要求 identity 读写后精确相等。
fn to_backend_quat(q: Quat) -> Quat {
    if q == Quat::IDENTITY {
        Quat::IDENTITY
    } else {
        runtime_to_backend_quat(q)
    }
}

fn from_backend_quat(q: Quat) -> Quat {
    if q == Quat::IDENTITY {
        Quat::IDENTITY
    } else {
        backend_to_runtime_quat(q)
    }
}

fn to_backend_transform(transform: BodyTransform) -> BodyTransform {
    BodyTransform {
        position: runtime_to_backend_vec3(transform.position),
        rotation: to_backend_quat(transform.rotation),
    }
}

fn from_backend_transform(transform: BodyTransform) -> BodyTransform {
    BodyTransform {
        position: backend_to_runtime_vec3(transform.position),
        rotation: from_backend_quat(transform.rotation),
    }
}

fn runtime_shape_to_backend(shape: ColliderShape) -> ColliderShape {
    match shape {
        ColliderShape::Box { half_extents } => ColliderShape::Box {
            half_extents: runtime_to_backend_vec3(half_extents),
        },
        other => other,
    }
}

fn backend_debug_shape_to_runtime(shape: DebugShape) -> DebugShape {
    match shape {
        DebugShape::Line { from, to, color } => DebugShape::Line {
            from: backend_to_runtime_vec3(from),
            to: backend_to_runtime_vec3(to),
            color,
        },
        DebugShape::Box {
            center,
            half_extents,
            rotation,
            color,
        } => DebugShape::Box {
            center: backend_to_runtime_vec3(center),
            half_extents: backend_to_runtime_vec3(half_extents),
            rotation: from_backend_quat(rotation),
            color,
        },
        DebugShape::Sphere {
            center,
            radius,
            color,
        } => DebugShape::Sphere {
            center: backend_to_runtime_vec3(center),
            radius,
            color,
        },
    }
}

/// Y-up 右手后端的适配器：内部仍用空后端承载句柄与变换，所有坐标显式转换。
#[derive(Debug, Default)]
struct YUpAdapterBackend {
    inner: NullPhysicsBackend,
    backend_shapes: Vec<DebugShape>,
}

impl YUpAdapterBackend {
    /// 测试用：注入后端坐标系的调试形状，验证 `debug_draw` 的反向映射。
    fn queue_backend_shapes(&mut self, shapes: Vec<DebugShape>) {
        self.backend_shapes = shapes;
    }
}

impl PhysicsBackend for YUpAdapterBackend {
    fn create_world(&mut self, gravity: Vec3) -> Result<(), PhysicsError> {
        self.inner.create_world(runtime_to_backend_vec3(gravity))
    }

    fn destroy_world(&mut self) -> Result<(), PhysicsError> {
        self.backend_shapes.clear();
        self.inner.destroy_world()
    }

    fn add_body(&mut self, desc: RigidBodyDesc) -> Result<BodyId, PhysicsError> {
        self.inner.add_body(RigidBodyDesc {
            kind: desc.kind,
            position: runtime_to_backend_vec3(desc.position),
            rotation: to_backend_quat(desc.rotation),
            linear_velocity: runtime_to_backend_vec3(desc.linear_velocity),
            angular_velocity: runtime_to_backend_vec3(desc.angular_velocity),
        })
    }

    fn remove_body(&mut self, body: BodyId) -> Result<(), PhysicsError> {
        self.inner.remove_body(body)
    }

    fn set_body_transform(
        &mut self,
        body: BodyId,
        transform: BodyTransform,
    ) -> Result<(), PhysicsError> {
        self.inner
            .set_body_transform(body, to_backend_transform(transform))
    }

    fn body_transform(&self, body: BodyId) -> Result<BodyTransform, PhysicsError> {
        self.inner.body_transform(body).map(from_backend_transform)
    }

    fn set_body_velocity(
        &mut self,
        body: BodyId,
        linear: Vec3,
        angular: Vec3,
    ) -> Result<(), PhysicsError> {
        self.inner.set_body_velocity(
            body,
            runtime_to_backend_vec3(linear),
            runtime_to_backend_vec3(angular),
        )
    }

    fn add_collider(
        &mut self,
        body: BodyId,
        desc: ColliderDesc,
    ) -> Result<ColliderId, PhysicsError> {
        self.inner.add_collider(
            body,
            ColliderDesc {
                shape: runtime_shape_to_backend(desc.shape),
                offset: runtime_to_backend_vec3(desc.offset),
                rotation: to_backend_quat(desc.rotation),
                sensor: desc.sensor,
            },
        )
    }

    fn remove_collider(&mut self, collider: ColliderId) -> Result<(), PhysicsError> {
        self.inner.remove_collider(collider)
    }

    fn step(&mut self, step: FixedStep) -> Result<(), PhysicsError> {
        self.inner.step(step)
    }

    fn drain_contact_events(&mut self) -> Vec<ContactPair> {
        self.inner.drain_contact_events()
    }

    fn raycast(&self, ray: Ray, max_distance: f32) -> Result<Option<RayHit>, PhysicsError> {
        self.inner
            .raycast(runtime_to_backend_ray(ray), max_distance)
            .map(|hit| {
                hit.map(|hit| RayHit {
                    normal: backend_to_runtime_direction(hit.normal),
                    ..hit
                })
            })
    }

    fn sweep(
        &self,
        shape: ColliderShape,
        transform: BodyTransform,
        direction: Vec3,
        max_distance: f32,
    ) -> Result<Option<SweepHit>, PhysicsError> {
        self.inner
            .sweep(
                runtime_shape_to_backend(shape),
                to_backend_transform(transform),
                runtime_to_backend_direction(direction),
                max_distance,
            )
            .map(|hit| {
                hit.map(|hit| SweepHit {
                    normal: backend_to_runtime_direction(hit.normal),
                    ..hit
                })
            })
    }

    fn overlap(
        &self,
        shape: ColliderShape,
        transform: BodyTransform,
    ) -> Result<Vec<OverlapHit>, PhysicsError> {
        self.inner.overlap(
            runtime_shape_to_backend(shape),
            to_backend_transform(transform),
        )
    }

    fn debug_draw(&self) -> Vec<DebugShape> {
        self.inner
            .debug_draw()
            .into_iter()
            .chain(
                self.backend_shapes
                    .iter()
                    .copied()
                    .map(backend_debug_shape_to_runtime),
            )
            .collect()
    }
}

struct YUpAdapterPlugin;

impl PhysicsPlugin for YUpAdapterPlugin {
    fn name(&self) -> &'static str {
        "example-y-up-adapter"
    }

    fn create_backend(&self) -> Box<dyn PhysicsBackend> {
        Box::new(YUpAdapterBackend::default())
    }
}

fn assert_vec_close(actual: Vec3, expected: Vec3) {
    assert!((actual.x - expected.x).abs() < 1e-4, "x: {actual:?}");
    assert!((actual.y - expected.y).abs() < 1e-4, "y: {actual:?}");
    assert!((actual.z - expected.z).abs() < 1e-4, "z: {actual:?}");
}

#[test]
fn adapter_backend_passes_reusable_contract() {
    let mut backend = YUpAdapterBackend::default();
    assert_backend_contract(&mut backend);
}

#[test]
fn plugin_installs_and_runs_full_lifecycle() {
    let mut runtime = PhysicsRuntime::new(
        Box::new(NullPhysicsBackend::new()),
        FixedStep::from_hz(60.0),
    );
    runtime
        .use_plugin(&YUpAdapterPlugin)
        .expect("install plugin");

    runtime
        .create_world(Vec3::new(0.0, 0.0, -980.0))
        .expect("create world");
    assert!(matches!(
        runtime.use_plugin(&YUpAdapterPlugin),
        Err(PhysicsError::WorldAlreadyCreated)
    ));

    let body = runtime
        .attach_body(
            7,
            RigidBodyDesc {
                position: Vec3::new(10.0, 20.0, 30.0),
                rotation: Quat::from_rotation_z(FRAC_PI_2),
                linear_velocity: Vec3::X,
                ..Default::default()
            },
        )
        .expect("attach body");
    assert_eq!(runtime.body_for(7), Some(body));
    assert_eq!(runtime.owner_of(body), Some(7));

    let expected = BodyTransform {
        position: Vec3::new(1.0, 2.0, 3.0),
        rotation: Quat::from_rotation_z(0.3),
    };
    runtime
        .set_body_transform(7, expected)
        .expect("set transform");
    let read_back = runtime.body_transform(7).expect("read transform");
    assert_vec_close(read_back.position, expected.position);
    assert_vec_close(read_back.rotation * Vec3::X, expected.rotation * Vec3::X);
    assert_vec_close(read_back.rotation * Vec3::Y, expected.rotation * Vec3::Y);

    let steps = runtime
        .advance(runtime.fixed_step().as_secs())
        .expect("advance");
    assert_eq!(steps, 1);
    assert!(runtime.drain_contacts().is_empty());
    assert!(runtime.debug_shapes().is_empty());

    runtime.destroy_world().expect("destroy world");
    assert!(!runtime.world_created());
}

#[test]
fn adapter_converts_debug_shapes_back_to_runtime_coordinates() {
    let mut backend = YUpAdapterBackend::default();
    backend.create_world(Vec3::ZERO).expect("create world");
    backend.queue_backend_shapes(vec![
        DebugShape::Line {
            from: runtime_to_backend_vec3(Vec3::new(10.0, 20.0, 30.0)),
            to: runtime_to_backend_vec3(Vec3::new(11.0, 21.0, 31.0)),
            color: DebugColor::default(),
        },
        DebugShape::Sphere {
            center: runtime_to_backend_vec3(Vec3::new(-1.0, 2.0, 3.0)),
            radius: 50.0,
            color: DebugColor::default(),
        },
    ]);

    let shapes = backend.debug_draw();
    assert_eq!(shapes.len(), 2);
    let DebugShape::Line { from, to, .. } = shapes[0] else {
        panic!("expected line");
    };
    assert_vec_close(from, Vec3::new(10.0, 20.0, 30.0));
    assert_vec_close(to, Vec3::new(11.0, 21.0, 31.0));
    let DebugShape::Sphere { center, radius, .. } = shapes[1] else {
        panic!("expected sphere");
    };
    assert_vec_close(center, Vec3::new(-1.0, 2.0, 3.0));
    assert_eq!(radius, 50.0);
}
