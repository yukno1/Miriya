//! M6 批次 B：场景物理组件与 `PhysicsRuntime` 的 Actor/Body 关联验证。
//!
//! 这里的 mock 后端只存在于测试包，不向仓库引入任何物理求解器。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use mir_math::{Quat, Transform, Vec3};
use mir_physics::{
    BodyId, BodyTransform, ColliderDesc, ColliderId, ColliderShape, FixedStep, Generation,
    OverlapHit, PhysicsBackend, PhysicsError, PhysicsRuntime, Ray, RayHit, RigidBodyDesc, SweepHit,
};
use mir_scene::{
    ActorId, PhysicsBodyConfig, PhysicsBodyKind, PhysicsColliderConfig, PhysicsColliderShape,
    PhysicsSyncReport, Scene, decode_scene, encode_scene,
};

#[derive(Clone, Default)]
struct RecordingState {
    world_created: bool,
    bodies: HashMap<BodyId, BodyTransform>,
    velocities: HashMap<BodyId, (Vec3, Vec3)>,
    colliders: HashMap<ColliderId, BodyId>,
    next_body: u32,
    next_collider: u32,
    ray_hit: Option<RayHit>,
}

#[derive(Clone, Default)]
struct RecordingPhysicsBackend {
    state: Arc<Mutex<RecordingState>>,
}

impl RecordingPhysicsBackend {
    fn record_body_transform(&self, body: BodyId, transform: BodyTransform) {
        self.state
            .lock()
            .expect("mock state lock")
            .bodies
            .insert(body, transform);
    }

    fn set_ray_hit(&self, hit: RayHit) {
        self.state.lock().expect("mock state lock").ray_hit = Some(hit);
    }

    fn transform_of(&self, body: BodyId) -> BodyTransform {
        self.state
            .lock()
            .expect("mock state lock")
            .bodies
            .get(&body)
            .copied()
            .expect("body should exist")
    }
}

impl PhysicsBackend for RecordingPhysicsBackend {
    fn create_world(&mut self, _gravity: Vec3) -> Result<(), PhysicsError> {
        let mut state = self.state.lock().expect("mock state lock");
        if state.world_created {
            return Err(PhysicsError::WorldAlreadyCreated);
        }
        state.world_created = true;
        Ok(())
    }

    fn destroy_world(&mut self) -> Result<(), PhysicsError> {
        let mut state = self.state.lock().expect("mock state lock");
        if !state.world_created {
            return Err(PhysicsError::WorldNotCreated);
        }
        state.world_created = false;
        state.bodies.clear();
        state.velocities.clear();
        state.colliders.clear();
        Ok(())
    }

    fn add_body(&mut self, desc: RigidBodyDesc) -> Result<BodyId, PhysicsError> {
        let mut state = self.state.lock().expect("mock state lock");
        if !state.world_created {
            return Err(PhysicsError::WorldNotCreated);
        }
        let body = BodyId::new(state.next_body, Generation::ZERO);
        state.next_body = state.next_body.wrapping_add(1);
        state.bodies.insert(
            body,
            BodyTransform {
                position: desc.position,
                rotation: desc.rotation,
            },
        );
        state
            .velocities
            .insert(body, (desc.linear_velocity, desc.angular_velocity));
        Ok(body)
    }

    fn remove_body(&mut self, body: BodyId) -> Result<(), PhysicsError> {
        let mut state = self.state.lock().expect("mock state lock");
        if state.bodies.remove(&body).is_none() {
            return Err(PhysicsError::InvalidBody(body));
        }
        state.velocities.remove(&body);
        state.colliders.retain(|_, owner| *owner != body);
        Ok(())
    }

    fn set_body_transform(
        &mut self,
        body: BodyId,
        transform: BodyTransform,
    ) -> Result<(), PhysicsError> {
        self.record_body_transform(body, transform);
        Ok(())
    }

    fn body_transform(&self, body: BodyId) -> Result<BodyTransform, PhysicsError> {
        self.state
            .lock()
            .expect("mock state lock")
            .bodies
            .get(&body)
            .copied()
            .ok_or(PhysicsError::InvalidBody(body))
    }

    fn set_body_velocity(
        &mut self,
        body: BodyId,
        linear: Vec3,
        angular: Vec3,
    ) -> Result<(), PhysicsError> {
        let mut state = self.state.lock().expect("mock state lock");
        if !state.bodies.contains_key(&body) {
            return Err(PhysicsError::InvalidBody(body));
        }
        state.velocities.insert(body, (linear, angular));
        Ok(())
    }

    fn add_collider(
        &mut self,
        body: BodyId,
        _desc: ColliderDesc,
    ) -> Result<ColliderId, PhysicsError> {
        let mut state = self.state.lock().expect("mock state lock");
        if !state.bodies.contains_key(&body) {
            return Err(PhysicsError::InvalidBody(body));
        }
        let collider = ColliderId::new(state.next_collider, Generation::ZERO);
        state.next_collider = state.next_collider.wrapping_add(1);
        state.colliders.insert(collider, body);
        Ok(collider)
    }

    fn remove_collider(&mut self, collider: ColliderId) -> Result<(), PhysicsError> {
        self.state
            .lock()
            .expect("mock state lock")
            .colliders
            .remove(&collider)
            .map(|_| ())
            .ok_or(PhysicsError::InvalidCollider(collider))
    }

    fn step(&mut self, step: FixedStep) -> Result<(), PhysicsError> {
        if !step.is_valid() {
            return Err(PhysicsError::InvalidFixedStep(step.as_secs()));
        }
        Ok(())
    }

    fn drain_contact_events(&mut self) -> Vec<mir_physics::ContactPair> {
        Vec::new()
    }

    fn raycast(&self, _ray: Ray, _max_distance: f32) -> Result<Option<RayHit>, PhysicsError> {
        Ok(self.state.lock().expect("mock state lock").ray_hit)
    }

    fn sweep(
        &self,
        _shape: ColliderShape,
        _transform: BodyTransform,
        _direction: Vec3,
        _max_distance: f32,
    ) -> Result<Option<SweepHit>, PhysicsError> {
        Ok(None)
    }

    fn overlap(
        &self,
        _shape: ColliderShape,
        _transform: BodyTransform,
    ) -> Result<Vec<OverlapHit>, PhysicsError> {
        Ok(Vec::new())
    }

    fn debug_draw(&self) -> Vec<mir_physics::DebugShape> {
        Vec::new()
    }

    fn is_deterministic(&self) -> bool {
        true
    }
}

fn make_runtime() -> (PhysicsRuntime, RecordingPhysicsBackend) {
    let backend = RecordingPhysicsBackend::default();
    let runtime = PhysicsRuntime::new(Box::new(backend.clone()), FixedStep::from_hz(60.0));
    (runtime, backend)
}

fn body_config(kind: PhysicsBodyKind) -> PhysicsBodyConfig {
    PhysicsBodyConfig {
        kind,
        colliders: vec![PhysicsColliderConfig::default()],
        ..Default::default()
    }
}

fn scene_with_body(kind: PhysicsBodyKind, position: Vec3, scale: Vec3) -> (Scene, ActorId) {
    let mut scene = Scene::new("physics");
    let id = scene
        .level
        .spawn_actor_with_transform("body", Transform::new(position, Quat::IDENTITY, scale))
        .expect("spawn actor");
    scene
        .level
        .set_physics_body(id, body_config(kind))
        .expect("set physics body");
    (scene, id)
}

fn assert_vec_close(actual: Vec3, expected: Vec3) {
    for (a, b) in actual.to_array().iter().zip(expected.to_array()) {
        assert!((a - b).abs() < 1e-4, "期望 {expected:?}，实际 {actual:?}");
    }
}

#[test]
fn actor_body_links_are_bidirectional_and_snapshot_rebuilds_them() {
    let (mut scene, id) = scene_with_body(
        PhysicsBodyKind::Static,
        Vec3::new(100.0, 0.0, 0.0),
        Vec3::ONE,
    );
    let (mut runtime, backend) = make_runtime();
    runtime.create_world(Vec3::ZERO).expect("create world");

    let report = scene.level.sync_physics(&mut runtime).expect("sync");
    assert_eq!(report.attached, 1);

    let body = runtime.body_for(id.get()).expect("body for actor");
    assert_eq!(runtime.owner_of(body), Some(id.get()));
    let collider = scene
        .level
        .physics_body(id)
        .expect("physics component")
        .collider(0)
        .expect("collider handle");
    assert_eq!(runtime.collider_owner(collider), Some(id.get()));
    assert_vec_close(
        backend.transform_of(body).position,
        Vec3::new(100.0, 0.0, 0.0),
    );

    let bytes = encode_scene(&scene).expect("encode scene");
    let mut loaded = decode_scene(&bytes).expect("decode scene");
    assert!(
        loaded
            .level
            .physics_body(id)
            .expect("physics component")
            .body()
            .is_none(),
        "快照不得保存运行时句柄"
    );

    let (mut loaded_runtime, _) = make_runtime();
    loaded_runtime
        .create_world(Vec3::ZERO)
        .expect("create loaded world");
    let loaded_report = loaded
        .level
        .sync_physics(&mut loaded_runtime)
        .expect("sync loaded");
    assert_eq!(loaded_report.attached, 1);
    let loaded_body = loaded_runtime
        .body_for(id.get())
        .expect("rebuilt body for actor");
    assert_eq!(loaded_runtime.owner_of(loaded_body), Some(id.get()));
}

#[test]
fn sync_respects_transform_authority_and_hierarchy() {
    let mut scene = Scene::new("authority");
    let parent = scene
        .level
        .spawn_actor_with_transform(
            "parent",
            Transform::from_position(Vec3::new(100.0, 0.0, 0.0)),
        )
        .expect("spawn parent");
    let child = scene
        .level
        .spawn_actor_with_transform(
            "child",
            Transform::new(Vec3::new(200.0, 0.0, 0.0), Quat::IDENTITY, Vec3::splat(2.0)),
        )
        .expect("spawn child");
    scene.level.set_parent(child, parent).expect("set parent");
    scene
        .level
        .set_physics_body(parent, body_config(PhysicsBodyKind::Static))
        .expect("parent physics");
    scene
        .level
        .set_physics_body(child, body_config(PhysicsBodyKind::Dynamic))
        .expect("child physics");

    let (mut runtime, backend) = make_runtime();
    runtime.create_world(Vec3::ZERO).expect("create world");
    scene
        .level
        .sync_physics(&mut runtime)
        .expect("initial sync");

    let child_body = runtime.body_for(child.get()).expect("child body");
    backend.record_body_transform(
        child_body,
        BodyTransform {
            position: Vec3::new(500.0, 0.0, 0.0),
            rotation: Quat::IDENTITY,
        },
    );
    let report = scene.level.sync_physics(&mut runtime).expect("pull sync");
    assert_eq!(report.pulled, 1);

    let local = scene.level.transform(child).expect("child transform");
    assert_vec_close(local.position, Vec3::new(400.0, 0.0, 0.0));
    assert_vec_close(local.scale, Vec3::splat(2.0));

    let parent_body = runtime.body_for(parent.get()).expect("parent body");
    assert_vec_close(
        backend.transform_of(parent_body).position,
        Vec3::new(100.0, 0.0, 0.0),
    );
}

#[test]
fn config_change_rebuilds_colliders_and_removal_prunes_runtime() {
    let (mut scene, id) = scene_with_body(PhysicsBodyKind::Kinematic, Vec3::ZERO, Vec3::ONE);
    let (mut runtime, _) = make_runtime();
    runtime.create_world(Vec3::ZERO).expect("create world");
    scene.level.sync_physics(&mut runtime).expect("sync");

    let old_collider = scene
        .level
        .physics_body(id)
        .expect("physics component")
        .collider(0)
        .expect("old collider");
    let mut changed = body_config(PhysicsBodyKind::Kinematic);
    changed.colliders.push(PhysicsColliderConfig {
        shape: PhysicsColliderShape::Box {
            half_extents: Vec3::splat(10.0),
        },
        ..Default::default()
    });
    scene
        .level
        .set_physics_body(id, changed)
        .expect("replace physics config");
    let report = scene
        .level
        .sync_physics(&mut runtime)
        .expect("rebuild sync");
    assert_eq!(report.rebuilt, 1);
    assert_eq!(runtime.collider_owner(old_collider), None);
    assert!(
        scene
            .level
            .physics_body(id)
            .expect("physics component")
            .collider(1)
            .is_some()
    );

    scene
        .level
        .remove_physics_body(id)
        .expect("remove physics component");
    let report = scene.level.sync_physics(&mut runtime).expect("remove sync");
    assert_eq!(report.removed, 1);
    assert_eq!(runtime.body_for(id.get()), None);

    scene
        .level
        .set_physics_body(id, body_config(PhysicsBodyKind::Static))
        .expect("restore physics component");
    scene.level.sync_physics(&mut runtime).expect("resync");
    scene.level.despawn_actor(id).expect("despawn actor");
    let report = scene
        .level
        .sync_physics(&mut runtime)
        .expect("despawn sync");
    assert_eq!(report.removed, 1);
    assert_eq!(runtime.attached_owners().count(), 0);
}

#[test]
fn sync_without_world_is_a_no_op() {
    let (mut scene, _) = scene_with_body(PhysicsBodyKind::Dynamic, Vec3::ZERO, Vec3::ONE);
    let (mut runtime, _) = make_runtime();
    let report = scene
        .level
        .sync_physics(&mut runtime)
        .expect("sync before world");
    assert_eq!(report, PhysicsSyncReport::default());
    assert_eq!(runtime.attached_owners().count(), 0);
}

#[test]
fn query_hit_can_be_resolved_back_to_actor() {
    let (mut scene, id) = scene_with_body(PhysicsBodyKind::Static, Vec3::ZERO, Vec3::ONE);
    let (mut runtime, backend) = make_runtime();
    runtime.create_world(Vec3::ZERO).expect("create world");
    scene.level.sync_physics(&mut runtime).expect("sync");

    let body = runtime.body_for(id.get()).expect("body");
    let collider = scene
        .level
        .physics_body(id)
        .expect("physics component")
        .collider(0)
        .expect("collider");
    backend.set_ray_hit(RayHit {
        body,
        collider,
        distance: 100.0,
        normal: Vec3::Z,
    });

    let hit = runtime
        .raycast(
            Ray {
                origin: Vec3::ZERO,
                direction: Vec3::X,
            },
            1000.0,
        )
        .expect("raycast")
        .expect("hit");
    assert_eq!(runtime.owner_of(hit.body), Some(id.get()));
}
