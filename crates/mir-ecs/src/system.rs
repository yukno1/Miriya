//! 系统与调度阶段定义。
//!
//! `System` 是对一个 ECS 世界施加副作用的单元。为兼容现有回调式查询、
//! 避免把 `hecs` 的借用生命周期泄漏到公共 API，系统以 `&mut World` 与
//! `f32` 步长为输入，资源通过 [`World`](crate::World) 的类型化资源接口访问。

use crate::Result;
use crate::world::World;

/// 调度阶段；阶段之间保持严格的先后执行顺序（README §9.1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SystemStage {
    PreUpdate,
    FixedUpdate,
    Update,
    PostUpdate,
    Extract,
    Render,
    Shutdown,
}

impl SystemStage {
    /// 所有阶段的固定顺序。
    pub const ALL: [SystemStage; 7] = [
        Self::PreUpdate,
        Self::FixedUpdate,
        Self::Update,
        Self::PostUpdate,
        Self::Extract,
        Self::Render,
        Self::Shutdown,
    ];
}

/// 系统单元：对世界施加一次逻辑更新。
///
/// 任意满足 `FnMut(&mut World, f32) -> Result<()>` 的闭包自动实现本 trait。
pub trait System {
    /// 执行系统。
    ///
    /// - `world`：实体、组件与资源容器；资源经 `World::get_resource*` 访问。
    /// - `dt`：本阶段步长（普通阶段为帧 dt，`FixedUpdate` 为固定步长）。
    fn run(&mut self, world: &mut World, dt: f32) -> Result<()>;

    /// 系统名，用于错误上下文；默认取类型名。
    fn name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
}

impl<F> System for F
where
    F: FnMut(&mut World, f32) -> Result<()>,
{
    fn run(&mut self, world: &mut World, dt: f32) -> Result<()> {
        self(world, dt)
    }
}
