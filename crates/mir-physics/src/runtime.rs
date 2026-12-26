//! 引擎侧物理胶水：固定步调度、句柄表、查询/事件/调试转发。
//!
//! 本模块不包含宽相/窄相、约束求解或角色控制器；所有实际求解都由注入的
//! [`PhysicsBackend`] 完成（ADR-0008）。坐标约定保持引擎的厘米 / Z-up / 左手系；
//! 需要 Y-up 后端时由后端作者在适配层显式使用 [`crate::interop`]。

use std::collections::HashMap;

use mir_math::Vec3;

use crate::backend::{
    BodyTransform, ColliderDesc, ColliderShape, ContactPair, DebugShape, FixedStep, OverlapHit,
    PhysicsBackend, PhysicsError, PhysicsPlugin, Ray, RayHit, RigidBodyDesc, SweepHit,
};
use crate::handle::{BodyId, ColliderId};
use crate::null::NullPhysicsBackend;

/// 单帧最多 accumulated 的物理步数，防止断点后“死亡螺旋”。
const DEFAULT_MAX_SUBSTEPS: usize = 8;
/// README §5.5：单帧 dt 上限 100 ms。
const MAX_FRAME_DT: f32 = 0.1;

/// 管理后端实例与固定步调度的运行时。
pub struct PhysicsRuntime {
    backend: Box<dyn PhysicsBackend>,
    step: FixedStep,
    max_substeps: usize,
    accumulator: f32,
    world_created: bool,
    step_count: u64,
    contacts: Vec<ContactPair>,
    debug_shapes: Vec<DebugShape>,
    owners: HashMap<u64, BodyId>,
    bodies: HashMap<BodyId, u64>,
    colliders: HashMap<ColliderId, BodyId>,
}

impl PhysicsRuntime {
    /// 用指定后端构造运行时。
    pub fn new(backend: Box<dyn PhysicsBackend>, step: FixedStep) -> Self {
        Self {
            backend,
            step,
            max_substeps: DEFAULT_MAX_SUBSTEPS,
            accumulator: 0.0,
            world_created: false,
            step_count: 0,
            contacts: Vec::new(),
            debug_shapes: Vec::new(),
            owners: HashMap::new(),
            bodies: HashMap::new(),
            colliders: HashMap::new(),
        }
    }

    /// 用内置空后端构造运行时；供 CI、服务器与未接入外部后端时使用。
    pub fn with_null_backend(step: FixedStep) -> Self {
        Self::new(Box::new(NullPhysicsBackend::new()), step)
    }

    /// 当前固定步长。
    pub const fn fixed_step(&self) -> FixedStep {
        self.step
    }

    /// 单帧最大固定步数。
    pub const fn max_substeps(&self) -> usize {
        self.max_substeps
    }

    /// 修改单帧最大固定步数（至少为 1）。
    pub fn set_max_substeps(&mut self, max_substeps: usize) {
        self.max_substeps = max_substeps.max(1);
    }

    /// 已执行的固定步总数。
    pub const fn step_count(&self) -> u64 {
        self.step_count
    }

    /// 世界是否已创建。
    pub const fn world_created(&self) -> bool {
        self.world_created
    }

    /// 底层后端（只读）。
    pub fn backend(&self) -> &dyn PhysicsBackend {
        self.backend.as_ref()
    }

    /// 底层后端（可写）。
    pub fn backend_mut(&mut self) -> &mut dyn PhysicsBackend {
        self.backend.as_mut()
    }

    /// 替换后端；世界已创建时拒绝，避免半途更换求解器。
    pub fn replace_backend(
        &mut self,
        backend: Box<dyn PhysicsBackend>,
    ) -> Result<(), PhysicsError> {
        if self.world_created {
            return Err(PhysicsError::WorldAlreadyCreated);
        }
        self.backend = backend;
        self.reset_frame_state();
        Ok(())
    }

    /// 通过现有 [`PhysicsPlugin`] 契约安装外部后端。
    pub fn use_plugin(&mut self, plugin: &dyn PhysicsPlugin) -> Result<(), PhysicsError> {
        self.replace_backend(plugin.create_backend())
    }

    /// 创建物理世界；重复创建交给后端报错。
    pub fn create_world(&mut self, gravity: Vec3) -> Result<(), PhysicsError> {
        self.backend.create_world(gravity)?;
        self.world_created = true;
        self.reset_frame_state();
        Ok(())
    }

    /// 销毁物理世界并清理句柄表。
    pub fn destroy_world(&mut self) -> Result<(), PhysicsError> {
        self.backend.destroy_world()?;
        self.world_created = false;
        self.reset_frame_state();
        Ok(())
    }

    fn reset_frame_state(&mut self) {
        self.accumulator = 0.0;
        self.contacts.clear();
        self.debug_shapes.clear();
        self.owners.clear();
        self.bodies.clear();
        self.colliders.clear();
    }

    /// 推进可变帧时间，返回本帧实际执行的固定步数。
    ///
    /// `dt` 先截断到 100 ms，余量跨帧保留；达到单步上限后丢弃多余余量。
    /// 世界尚未创建或 `dt` 非正时只刷新事件/调试数据，不推进物理。
    pub fn advance(&mut self, dt: f32) -> Result<usize, PhysicsError> {
        let mut steps = 0;
        if self.world_created && dt.is_finite() && dt > 0.0 {
            self.accumulator += dt.min(MAX_FRAME_DT);
            let step_secs = self.step.as_secs();
            while self.accumulator >= step_secs && steps < self.max_substeps {
                self.backend.step(self.step)?;
                self.accumulator -= step_secs;
                steps += 1;
                self.step_count += 1;
            }
            if steps == self.max_substeps {
                self.accumulator = self.accumulator.min(step_secs);
            }
        }

        if self.world_created {
            self.contacts.extend(self.backend.drain_contact_events());
            self.debug_shapes = self.backend.debug_draw();
        }
        Ok(steps)
    }

    /// 取走自上次调用以来的接触事件。
    pub fn drain_contacts(&mut self) -> Vec<ContactPair> {
        std::mem::take(&mut self.contacts)
    }

    /// 本帧缓存的调试绘制形状（引擎只收集，不接触 GPU）。
    pub fn debug_shapes(&self) -> &[DebugShape] {
        &self.debug_shapes
    }

    /// 为 owner 附加刚体，建立双向句柄映射。
    pub fn attach_body(&mut self, owner: u64, desc: RigidBodyDesc) -> Result<BodyId, PhysicsError> {
        if self.owners.contains_key(&owner) {
            return Err(PhysicsError::Backend(format!(
                "owner {owner} already has a physics body"
            )));
        }
        let body = self.backend.add_body(desc)?;
        self.owners.insert(owner, body);
        self.bodies.insert(body, owner);
        Ok(body)
    }

    /// 删除 owner 的刚体及其碰撞体映射；未知 owner 返回 `InvalidBody`。
    pub fn remove_body(&mut self, owner: u64) -> Result<(), PhysicsError> {
        let body = *self
            .owners
            .get(&owner)
            .ok_or_else(|| PhysicsError::Backend(format!("no physics body for owner {owner}")))?;
        self.backend.remove_body(body)?;
        self.owners.remove(&owner);
        self.bodies.remove(&body);
        self.colliders.retain(|_, attached| *attached != body);
        Ok(())
    }

    /// 按 owner 查询刚体句柄。
    pub fn body_for(&self, owner: u64) -> Option<BodyId> {
        self.owners.get(&owner).copied()
    }

    /// 按刚体句柄反查 owner。
    pub fn owner_of(&self, body: BodyId) -> Option<u64> {
        self.bodies.get(&body).copied()
    }

    /// 当前已附加刚体的 owner（顺序不确定）。
    ///
    /// 供场景层对账：已从场景移除的 Actor 可据此清理运行时映射。
    pub fn attached_owners(&self) -> impl Iterator<Item = u64> + '_ {
        self.owners.keys().copied()
    }

    /// 写入 owner 对应刚体的世界变换。
    pub fn set_body_transform(
        &mut self,
        owner: u64,
        transform: BodyTransform,
    ) -> Result<(), PhysicsError> {
        let body = self.require_body(owner)?;
        self.backend.set_body_transform(body, transform)
    }

    /// 读取 owner 对应刚体的世界变换。
    pub fn body_transform(&self, owner: u64) -> Result<BodyTransform, PhysicsError> {
        let body = self.require_body(owner)?;
        self.backend.body_transform(body)
    }

    /// 写入 owner 对应刚体的速度。
    pub fn set_body_velocity(
        &mut self,
        owner: u64,
        linear: Vec3,
        angular: Vec3,
    ) -> Result<(), PhysicsError> {
        let body = self.require_body(owner)?;
        self.backend.set_body_velocity(body, linear, angular)
    }

    /// 为 owner 对应刚体添加碰撞体。
    pub fn add_collider(
        &mut self,
        owner: u64,
        desc: ColliderDesc,
    ) -> Result<ColliderId, PhysicsError> {
        let body = self.require_body(owner)?;
        let collider = self.backend.add_collider(body, desc)?;
        self.colliders.insert(collider, body);
        Ok(collider)
    }

    /// 删除碰撞体并清理映射。
    pub fn remove_collider(&mut self, collider: ColliderId) -> Result<(), PhysicsError> {
        self.backend.remove_collider(collider)?;
        self.colliders.remove(&collider);
        Ok(())
    }

    /// 碰撞体所属刚体的 owner；句柄失效后返回 `None`。
    pub fn collider_owner(&self, collider: ColliderId) -> Option<u64> {
        let body = self.colliders.get(&collider)?;
        self.owner_of(*body)
    }

    /// 射线查询；参数使用引擎坐标约定。
    pub fn raycast(&self, ray: Ray, max_distance: f32) -> Result<Option<RayHit>, PhysicsError> {
        self.backend.raycast(ray, max_distance)
    }

    /// 扫掠查询；参数使用引擎坐标约定。
    pub fn sweep(
        &self,
        shape: ColliderShape,
        transform: BodyTransform,
        direction: Vec3,
        max_distance: f32,
    ) -> Result<Option<SweepHit>, PhysicsError> {
        self.backend
            .sweep(shape, transform, direction, max_distance)
    }

    /// 重叠查询；参数使用引擎坐标约定。
    pub fn overlap(
        &self,
        shape: ColliderShape,
        transform: BodyTransform,
    ) -> Result<Vec<OverlapHit>, PhysicsError> {
        self.backend.overlap(shape, transform)
    }

    /// 导出后端内部状态；引擎不解析其内容。
    pub fn export_state(&self) -> Result<Option<Vec<u8>>, PhysicsError> {
        self.backend.export_state()
    }

    /// 导入后端内部状态。
    pub fn import_state(&mut self, state: &[u8]) -> Result<(), PhysicsError> {
        self.backend.import_state(state)
    }

    /// 后端是否声明确定性；引擎不以此名义做任何承诺。
    pub fn is_deterministic(&self) -> bool {
        self.backend.is_deterministic()
    }

    fn require_body(&self, owner: u64) -> Result<BodyId, PhysicsError> {
        self.body_for(owner)
            .ok_or_else(|| PhysicsError::Backend(format!("no physics body for owner {owner}")))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::backend::RigidBodyDesc;
    use crate::handle::Generation;
    use crate::null::NullPhysicsBackend;

    struct NullPlugin;

    impl PhysicsPlugin for NullPlugin {
        fn name(&self) -> &'static str {
            "null-test"
        }

        fn create_backend(&self) -> Box<dyn PhysicsBackend> {
            Box::new(NullPhysicsBackend::new())
        }
    }

    fn runtime() -> PhysicsRuntime {
        PhysicsRuntime::with_null_backend(FixedStep::from_hz(60.0))
    }

    struct FailingRemovalBackend {
        fail: Arc<AtomicBool>,
        bodies: HashMap<BodyId, BodyTransform>,
        next_slot: u32,
    }

    impl FailingRemovalBackend {
        fn new(fail: Arc<AtomicBool>) -> Self {
            Self {
                fail,
                bodies: HashMap::new(),
                next_slot: 0,
            }
        }
    }

    impl PhysicsBackend for FailingRemovalBackend {
        fn create_world(&mut self, _gravity: Vec3) -> Result<(), PhysicsError> {
            Ok(())
        }

        fn destroy_world(&mut self) -> Result<(), PhysicsError> {
            self.bodies.clear();
            Ok(())
        }

        fn add_body(&mut self, desc: RigidBodyDesc) -> Result<BodyId, PhysicsError> {
            let id = BodyId::new(self.next_slot, Generation::ZERO);
            self.next_slot = self.next_slot.wrapping_add(1);
            self.bodies.insert(
                id,
                BodyTransform {
                    position: desc.position,
                    rotation: desc.rotation,
                },
            );
            Ok(id)
        }

        fn remove_body(&mut self, body: BodyId) -> Result<(), PhysicsError> {
            if self.fail.load(Ordering::SeqCst) {
                return Err(PhysicsError::Backend(
                    "injected removal failure".to_string(),
                ));
            }
            self.bodies
                .remove(&body)
                .map(|_| ())
                .ok_or(PhysicsError::InvalidBody(body))
        }

        fn set_body_transform(
            &mut self,
            body: BodyId,
            transform: BodyTransform,
        ) -> Result<(), PhysicsError> {
            let slot = self
                .bodies
                .get_mut(&body)
                .ok_or(PhysicsError::InvalidBody(body))?;
            *slot = transform;
            Ok(())
        }

        fn body_transform(&self, body: BodyId) -> Result<BodyTransform, PhysicsError> {
            self.bodies
                .get(&body)
                .copied()
                .ok_or(PhysicsError::InvalidBody(body))
        }

        fn set_body_velocity(
            &mut self,
            _body: BodyId,
            _linear: Vec3,
            _angular: Vec3,
        ) -> Result<(), PhysicsError> {
            Ok(())
        }

        fn add_collider(
            &mut self,
            _body: BodyId,
            _desc: ColliderDesc,
        ) -> Result<ColliderId, PhysicsError> {
            Ok(ColliderId::new(0, Generation::ZERO))
        }

        fn remove_collider(&mut self, _collider: ColliderId) -> Result<(), PhysicsError> {
            Ok(())
        }

        fn step(&mut self, _step: FixedStep) -> Result<(), PhysicsError> {
            Ok(())
        }

        fn drain_contact_events(&mut self) -> Vec<ContactPair> {
            Vec::new()
        }

        fn raycast(&self, _ray: Ray, _max_distance: f32) -> Result<Option<RayHit>, PhysicsError> {
            Ok(None)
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

        fn debug_draw(&self) -> Vec<DebugShape> {
            Vec::new()
        }
    }

    #[test]
    fn advance_requires_world_and_caps_delta() {
        let mut runtime = runtime();
        assert_eq!(runtime.advance(1.0).expect("advance before world"), 0);

        runtime.create_world(Vec3::ZERO).expect("create world");
        let step = runtime.fixed_step().as_secs();
        assert_eq!(runtime.advance(step * 2.5).expect("advance"), 2);
        assert_eq!(runtime.advance(step * 0.4).expect("advance"), 0);
        assert_eq!(runtime.advance(step * 0.9).expect("advance"), 1);
        assert_eq!(runtime.step_count(), 3);

        runtime.set_max_substeps(4);
        assert_eq!(runtime.advance(100.0).expect("clamped advance"), 4);
    }

    #[test]
    fn handle_table_tracks_owners_and_rejects_stale_entries() {
        let mut runtime = runtime();
        runtime.create_world(Vec3::ZERO).expect("create world");

        let a = runtime
            .attach_body(101, RigidBodyDesc::default())
            .expect("attach a");
        let b = runtime
            .attach_body(202, RigidBodyDesc::default())
            .expect("attach b");
        assert_ne!(a, b);
        assert_eq!(runtime.body_for(101), Some(a));
        assert_eq!(runtime.owner_of(a), Some(101));
        let mut owners: Vec<u64> = runtime.attached_owners().collect();
        owners.sort_unstable();
        assert_eq!(owners, vec![101, 202]);

        let collider = runtime
            .add_collider(101, ColliderDesc::default())
            .expect("add collider");
        assert_eq!(runtime.collider_owner(collider), Some(101));
        runtime.remove_collider(collider).expect("remove collider");
        assert_eq!(runtime.collider_owner(collider), None);

        runtime.remove_body(101).expect("remove body");
        assert_eq!(runtime.body_for(101), None);
        assert!(runtime.body_transform(101).is_err());
        assert!(runtime.attach_body(101, RigidBodyDesc::default()).is_ok());
    }

    #[test]
    fn plugin_install_and_world_lifecycle() {
        let mut runtime = runtime();
        runtime.use_plugin(&NullPlugin).expect("install plugin");
        runtime
            .create_world(Vec3::new(0.0, 0.0, -980.0))
            .expect("world");
        assert!(runtime.world_created());
        assert!(runtime.use_plugin(&NullPlugin).is_err());
        runtime.destroy_world().expect("destroy world");
        assert!(!runtime.world_created());
        assert_eq!(runtime.advance(1.0).expect("advance after destroy"), 0);
    }

    #[test]
    fn remove_body_keeps_mappings_when_backend_fails() {
        let fail = Arc::new(AtomicBool::new(true));
        let mut runtime = PhysicsRuntime::new(
            Box::new(FailingRemovalBackend::new(Arc::clone(&fail))),
            FixedStep::from_hz(60.0),
        );
        runtime.create_world(Vec3::ZERO).expect("create world");
        let body = runtime
            .attach_body(77, RigidBodyDesc::default())
            .expect("attach body");
        let collider = runtime
            .add_collider(77, ColliderDesc::default())
            .expect("add collider");

        assert!(matches!(
            runtime.remove_body(77),
            Err(PhysicsError::Backend(_))
        ));
        assert_eq!(runtime.body_for(77), Some(body));
        assert_eq!(runtime.owner_of(body), Some(77));
        assert_eq!(runtime.collider_owner(collider), Some(77));

        fail.store(false, Ordering::SeqCst);
        runtime.remove_body(77).expect("remove body after recovery");
        assert_eq!(runtime.body_for(77), None);
        assert_eq!(runtime.owner_of(body), None);
        assert_eq!(runtime.collider_owner(collider), None);
    }
}
