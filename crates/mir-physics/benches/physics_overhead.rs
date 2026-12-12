//! M6 Gate 5：引擎侧物理调度/查询开销基准（不含外部后端求解时间）。

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use mir_math::{Quat, Vec3};
use mir_physics::{
    BodyId, BodyTransform, ColliderDesc, ColliderId, ColliderShape, ContactPair, DebugColor,
    DebugShape, FixedStep, NullPhysicsBackend, OverlapHit, PhysicsBackend, PhysicsError,
    PhysicsRuntime, Ray, RayHit, RigidBodyDesc, SweepHit,
};

const BODY_COUNT: usize = 256;
const SHAPE_COUNT: usize = 64;

/// 只返回固定调试形状的 dev-only 后端；不实现任何求解逻辑，也不进入生产 crate。
struct ShapeBackend {
    inner: NullPhysicsBackend,
    shapes: Vec<DebugShape>,
}

impl ShapeBackend {
    fn new(shapes: Vec<DebugShape>) -> Self {
        Self {
            inner: NullPhysicsBackend::new(),
            shapes,
        }
    }
}

impl PhysicsBackend for ShapeBackend {
    fn create_world(&mut self, gravity: Vec3) -> Result<(), PhysicsError> {
        self.inner.create_world(gravity)
    }

    fn destroy_world(&mut self) -> Result<(), PhysicsError> {
        self.inner.destroy_world()
    }

    fn add_body(&mut self, desc: RigidBodyDesc) -> Result<BodyId, PhysicsError> {
        self.inner.add_body(desc)
    }

    fn remove_body(&mut self, body: BodyId) -> Result<(), PhysicsError> {
        self.inner.remove_body(body)
    }

    fn set_body_transform(
        &mut self,
        body: BodyId,
        transform: BodyTransform,
    ) -> Result<(), PhysicsError> {
        self.inner.set_body_transform(body, transform)
    }

    fn body_transform(&self, body: BodyId) -> Result<BodyTransform, PhysicsError> {
        self.inner.body_transform(body)
    }

    fn set_body_velocity(
        &mut self,
        body: BodyId,
        linear: Vec3,
        angular: Vec3,
    ) -> Result<(), PhysicsError> {
        self.inner.set_body_velocity(body, linear, angular)
    }

    fn add_collider(
        &mut self,
        body: BodyId,
        desc: ColliderDesc,
    ) -> Result<ColliderId, PhysicsError> {
        self.inner.add_collider(body, desc)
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
        self.inner.raycast(ray, max_distance)
    }

    fn sweep(
        &self,
        shape: ColliderShape,
        transform: BodyTransform,
        direction: Vec3,
        max_distance: f32,
    ) -> Result<Option<SweepHit>, PhysicsError> {
        self.inner.sweep(shape, transform, direction, max_distance)
    }

    fn overlap(
        &self,
        shape: ColliderShape,
        transform: BodyTransform,
    ) -> Result<Vec<OverlapHit>, PhysicsError> {
        self.inner.overlap(shape, transform)
    }

    fn debug_draw(&self) -> Vec<DebugShape> {
        self.shapes.clone()
    }
}

fn debug_shapes(count: usize) -> Vec<DebugShape> {
    (0..count)
        .map(|index| {
            let x = index as f32;
            match index % 3 {
                0 => DebugShape::Line {
                    from: Vec3::new(x, 0.0, 0.0),
                    to: Vec3::new(x + 1.0, 0.0, 0.0),
                    color: DebugColor {
                        r: 255,
                        g: 0,
                        b: 0,
                        a: 255,
                    },
                },
                1 => DebugShape::Box {
                    center: Vec3::new(x, 0.0, 0.0),
                    half_extents: Vec3::splat(0.5),
                    rotation: Quat::IDENTITY,
                    color: DebugColor {
                        r: 0,
                        g: 255,
                        b: 0,
                        a: 255,
                    },
                },
                _ => DebugShape::Sphere {
                    center: Vec3::new(x, 0.0, 0.0),
                    radius: 0.5,
                    color: DebugColor {
                        r: 0,
                        g: 0,
                        b: 255,
                        a: 255,
                    },
                },
            }
        })
        .collect()
}

fn runtime_with_bodies() -> PhysicsRuntime {
    let mut runtime = PhysicsRuntime::with_null_backend(FixedStep::from_hz(60.0));
    runtime
        .create_world(Vec3::ZERO)
        .expect("创建基准物理世界失败");
    for owner in 0..BODY_COUNT {
        runtime
            .attach_body(owner as u64, RigidBodyDesc::default())
            .expect("附加基准刚体失败");
    }
    runtime
}

fn physics_overhead_benchmark(c: &mut Criterion) {
    let step = 1.0 / 60.0;

    let mut without_world = PhysicsRuntime::with_null_backend(FixedStep::from_hz(60.0));
    c.bench_function("advance_without_world", |b| {
        b.iter(|| black_box(without_world.advance(black_box(step)).expect("推进失败")));
    });

    let mut with_world = PhysicsRuntime::with_null_backend(FixedStep::from_hz(60.0));
    with_world
        .create_world(Vec3::ZERO)
        .expect("创建基准物理世界失败");
    c.bench_function("advance_with_world_null_backend", |b| {
        b.iter(|| black_box(with_world.advance(black_box(step)).expect("推进失败")));
    });

    let runtime = runtime_with_bodies();
    let bodies: Vec<BodyId> = (0..BODY_COUNT)
        .map(|owner| runtime.body_for(owner as u64).expect("基准刚体句柄缺失"))
        .collect();
    c.bench_function("body_handle_mapping_256", |b| {
        b.iter(|| {
            for (owner, body) in (0..BODY_COUNT).zip(bodies.iter().copied()) {
                black_box(runtime.body_for(black_box(owner as u64)));
                black_box(runtime.owner_of(black_box(body)));
            }
        });
    });

    c.bench_function("queries_null_backend", |b| {
        let ray = Ray {
            origin: Vec3::ZERO,
            direction: Vec3::Z,
        };
        let shape = ColliderShape::Sphere { radius: 1.0 };
        let transform = BodyTransform::default();
        b.iter(|| {
            black_box(runtime.raycast(ray, 100.0).expect("射线查询失败"));
            black_box(
                runtime
                    .sweep(shape, transform, Vec3::Z, 100.0)
                    .expect("扫掠查询失败"),
            );
            black_box(runtime.overlap(shape, transform).expect("重叠查询失败"));
        });
    });

    let mut shape_runtime = PhysicsRuntime::new(
        Box::new(ShapeBackend::new(debug_shapes(SHAPE_COUNT))),
        FixedStep::from_hz(60.0),
    );
    shape_runtime
        .create_world(Vec3::ZERO)
        .expect("创建基准物理世界失败");
    c.bench_function("debug_shape_cache_64", |b| {
        b.iter(|| {
            shape_runtime.advance(black_box(step)).expect("推进失败");
            black_box(shape_runtime.debug_shapes().len());
        });
    });
}

criterion_group!(benches, physics_overhead_benchmark);
criterion_main!(benches);
