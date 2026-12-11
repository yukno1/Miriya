//! M6：外部后端以测试专用 mock 实现 `PhysicsBackend`，验证引擎侧胶水。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use mir_math::Vec3;
use mir_physics::{
    BodyId, BodyTransform, ColliderDesc, ColliderId, ColliderShape, ContactPair, ContactState,
    DebugColor, DebugShape, FixedStep, Generation, OverlapHit, PhysicsBackend, PhysicsError,
    PhysicsPlugin, PhysicsRuntime, Ray, RayHit, RigidBodyDesc, SweepHit, assert_backend_contract,
};

#[derive(Clone, Default)]
struct RecordingState {
    world_created: bool,
    bodies: HashMap<BodyId, BodyTransform>,
    velocities: HashMap<BodyId, (Vec3, Vec3)>,
    colliders: HashMap<ColliderId, BodyId>,
    next_body: u32,
    next_collider: u32,
    steps: usize,
    raycasts: usize,
    sweeps: usize,
    overlaps: usize,
    contacts: Vec<ContactPair>,
    debug_shapes: Vec<DebugShape>,
}

#[derive(Clone, Default)]
struct MockPhysicsBackend {
    state: Arc<Mutex<RecordingState>>,
}

impl MockPhysicsBackend {
    fn queue_contact(&self, a: BodyId, b: BodyId, state: ContactState) {
        self.state
            .lock()
            .expect("mock state lock")
            .contacts
            .push(ContactPair { a, b, state });
    }

    fn set_debug_shapes(&self, shapes: Vec<DebugShape>) {
        self.state.lock().expect("mock state lock").debug_shapes = shapes;
    }
}

impl PhysicsBackend for MockPhysicsBackend {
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
        state.contacts.clear();
        state.debug_shapes.clear();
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
        let mut state = self.state.lock().expect("mock state lock");
        let slot = state
            .bodies
            .get_mut(&body)
            .ok_or(PhysicsError::InvalidBody(body))?;
        *slot = transform;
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
        let slot = state
            .velocities
            .get_mut(&body)
            .ok_or(PhysicsError::InvalidBody(body))?;
        *slot = (linear, angular);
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
        let mut state = self.state.lock().expect("mock state lock");
        state
            .colliders
            .remove(&collider)
            .map(|_| ())
            .ok_or(PhysicsError::InvalidCollider(collider))
    }

    fn step(&mut self, step: FixedStep) -> Result<(), PhysicsError> {
        let mut state = self.state.lock().expect("mock state lock");
        if !state.world_created {
            return Err(PhysicsError::WorldNotCreated);
        }
        if !step.is_valid() {
            return Err(PhysicsError::InvalidFixedStep(step.as_secs()));
        }
        let velocities = state.velocities.clone();
        for (body, transform) in state.bodies.iter_mut() {
            if let Some((linear, _angular)) = velocities.get(body) {
                transform.position += *linear * step.as_secs();
            }
        }
        state.steps += 1;
        Ok(())
    }

    fn drain_contact_events(&mut self) -> Vec<ContactPair> {
        std::mem::take(&mut self.state.lock().expect("mock state lock").contacts)
    }

    fn raycast(&self, _ray: Ray, _max_distance: f32) -> Result<Option<RayHit>, PhysicsError> {
        self.state.lock().expect("mock state lock").raycasts += 1;
        Ok(None)
    }

    fn sweep(
        &self,
        _shape: ColliderShape,
        _transform: BodyTransform,
        _direction: Vec3,
        _max_distance: f32,
    ) -> Result<Option<SweepHit>, PhysicsError> {
        self.state.lock().expect("mock state lock").sweeps += 1;
        Ok(None)
    }

    fn overlap(
        &self,
        _shape: ColliderShape,
        _transform: BodyTransform,
    ) -> Result<Vec<OverlapHit>, PhysicsError> {
        self.state.lock().expect("mock state lock").overlaps += 1;
        Ok(Vec::new())
    }

    fn debug_draw(&self) -> Vec<DebugShape> {
        self.state
            .lock()
            .expect("mock state lock")
            .debug_shapes
            .clone()
    }

    fn is_deterministic(&self) -> bool {
        true
    }
}

struct MockPlugin(MockPhysicsBackend);

impl PhysicsPlugin for MockPlugin {
    fn name(&self) -> &'static str {
        "mock-physics"
    }

    fn create_backend(&self) -> Box<dyn PhysicsBackend> {
        Box::new(self.0.clone())
    }
}

#[test]
fn mock_backend_passes_reusable_contract() {
    let mut backend = MockPhysicsBackend::default();
    assert_backend_contract(&mut backend);
    assert_eq!(backend.state.lock().expect("mock state lock").steps, 60);
}

#[test]
fn runtime_advances_steps_and_forwards_queries_events_and_debug() {
    let mock = MockPhysicsBackend::default();
    let mut runtime = PhysicsRuntime::new(Box::new(mock.clone()), FixedStep::from_hz(60.0));
    runtime.create_world(Vec3::ZERO).expect("create world");

    let a = runtime
        .attach_body(
            7,
            RigidBodyDesc {
                linear_velocity: Vec3::new(60.0, 0.0, 0.0),
                ..Default::default()
            },
        )
        .expect("attach a");
    let b = runtime
        .attach_body(8, RigidBodyDesc::default())
        .expect("attach b");
    let collider = runtime
        .add_collider(7, ColliderDesc::default())
        .expect("add collider");

    mock.queue_contact(a, b, ContactState::Started);
    mock.set_debug_shapes(vec![DebugShape::Line {
        from: Vec3::ZERO,
        to: Vec3::X,
        color: DebugColor::default(),
    }]);

    let step = runtime.fixed_step().as_secs();
    assert_eq!(runtime.advance(step * 2.5).expect("advance"), 2);
    assert_eq!(mock.state.lock().expect("mock state lock").steps, 2);
    assert_eq!(
        runtime.body_transform(7).expect("transform").position.x,
        2.0
    );

    assert_eq!(runtime.drain_contacts().len(), 1);
    assert!(runtime.drain_contacts().is_empty());
    assert_eq!(runtime.debug_shapes().len(), 1);

    runtime
        .raycast(
            Ray {
                origin: Vec3::ZERO,
                direction: Vec3::X,
            },
            100.0,
        )
        .expect("raycast");
    runtime
        .sweep(
            ColliderShape::Sphere { radius: 1.0 },
            BodyTransform::default(),
            Vec3::X,
            10.0,
        )
        .expect("sweep");
    runtime
        .overlap(
            ColliderShape::Sphere { radius: 1.0 },
            BodyTransform::default(),
        )
        .expect("overlap");
    let state = mock.state.lock().expect("mock state lock");
    assert_eq!((state.raycasts, state.sweeps, state.overlaps), (1, 1, 1));
    drop(state);

    runtime.remove_body(7).expect("remove body");
    assert_eq!(runtime.body_for(7), None);
    assert_eq!(runtime.collider_owner(collider), None);
    assert!(runtime.is_deterministic());
}

#[test]
fn plugin_installs_external_backend() {
    let mut runtime = PhysicsRuntime::with_null_backend(FixedStep::default());
    runtime
        .use_plugin(&MockPlugin(MockPhysicsBackend::default()))
        .expect("install mock plugin");
    assert!(runtime.is_deterministic());
    runtime.create_world(Vec3::ZERO).expect("create world");
    assert!(runtime.world_created());
    assert!(
        runtime
            .use_plugin(&MockPlugin(MockPhysicsBackend::default()))
            .is_err()
    );
}
