//! 游戏框架薄层：游戏模式、玩家状态、控制器与 Pawn 的对应物。
//!
//! 不模拟 UE 的继承层级（ADR-0002）：对象以 struct/enum + 世代句柄表达，
//! 具体玩法规则由上层（未来 C# 脚本）注入，引擎只负责通用流程与事件。

use mir_ecs::Entity;
use mir_input::ActionValue;
use mir_math::Vec3;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 游戏玩法错误。
#[derive(Debug, Error, PartialEq)]
pub enum GameplayError {
    /// 控制器不存在或句柄失效。
    #[error("玩家控制器 {0:?} 不存在")]
    UnknownController(Entity),
    /// 控制器未占有 Pawn。
    #[error("玩家控制器 {0:?} 未占有 Pawn")]
    NoPawn(Entity),
    /// Pawn 已死亡，无法执行该操作。
    #[error("Pawn {0:?} 已死亡")]
    PawnDead(Entity),
    /// 目标实体没有 Pawn 组件（无效或已失效的 Pawn 句柄）。
    #[error("Pawn 句柄 {0:?} 不存在")]
    UnknownPawn(Entity),
    /// 动作未映射到任何控制器行为。
    #[error("动作 {0} 未映射")]
    UnmappedAction(String),
    /// 底层 ECS 操作失败。
    #[error("ECS 操作失败：{0}")]
    Ecs(#[from] mir_ecs::EcsError),
}

/// 游戏玩法便捷结果类型。
pub type Result<T> = std::result::Result<T, GameplayError>;

/// 稳定 Pawn 标识（世代无关，序列化友好）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PawnId(pub u64);

impl PawnId {
    /// 构造 Pawn 标识。
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// 原始数值。
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Pawn 生命周期状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PawnLife {
    #[default]
    Alive,
    Dead,
}

/// Pawn 组件：可被控制器占有的游戏实体外观。
#[derive(Debug, Clone, PartialEq)]
pub struct Pawn {
    id: PawnId,
    health: f32,
    max_health: f32,
    life: PawnLife,
}

impl Pawn {
    /// 创建满血 Pawn。
    pub fn new(id: PawnId, max_health: f32) -> Self {
        Self {
            id,
            health: max_health,
            max_health,
            life: PawnLife::Alive,
        }
    }

    /// Pawn 标识。
    pub fn id(&self) -> PawnId {
        self.id
    }

    /// 当前生命值。
    pub fn health(&self) -> f32 {
        self.health
    }

    /// 生命上限。
    pub fn max_health(&self) -> f32 {
        self.max_health
    }

    /// 从存档恢复生命与存活状态。
    pub(crate) fn apply_snapshot(&mut self, health: f32, alive: bool) {
        self.health = health.clamp(0.0, self.max_health);
        self.life = if alive && health > 0.0 {
            PawnLife::Alive
        } else {
            PawnLife::Dead
        };
    }

    /// 生命周期状态。
    pub fn life(&self) -> PawnLife {
        self.life
    }

    /// 是否存活。
    pub fn is_alive(&self) -> bool {
        self.life == PawnLife::Alive
    }

    /// 应用伤害，返回是否致死；死亡后生命归零。
    pub fn apply_damage(&mut self, amount: f32) -> bool {
        if !self.is_alive() || amount <= 0.0 {
            return false;
        }
        self.health = (self.health - amount).max(0.0);
        if self.health == 0.0 {
            self.life = PawnLife::Dead;
            return true;
        }
        false
    }

    /// 重置为满血存活状态（重生用）。
    pub fn reset(&mut self) {
        self.health = self.max_health;
        self.life = PawnLife::Alive;
    }
}

/// 玩家状态：分数与占有的 Pawn。
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerState {
    controller: Entity,
    score: u32,
    possessed: Option<Entity>,
}

impl PlayerState {
    /// 创建初始玩家状态。
    pub fn new(controller: Entity) -> Self {
        Self {
            controller,
            score: 0,
            possessed: None,
        }
    }

    /// 所属控制器。
    pub fn controller(&self) -> Entity {
        self.controller
    }

    /// 当前分数。
    pub fn score(&self) -> u32 {
        self.score
    }

    /// 当前占有的 Pawn（若有）。
    pub fn possessed(&self) -> Option<Entity> {
        self.possessed
    }

    fn award(&mut self, points: u32) {
        self.score = self.score.saturating_add(points);
    }

    /// 从存档恢复分数。
    pub(crate) fn set_score(&mut self, score: u32) {
        self.score = score;
    }
}

/// 玩家控制器：输入路由与占有关系的载体。
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerController {
    id: Entity,
    state: PlayerState,
}

impl PlayerController {
    /// 创建控制器；`id` 由 [`GameplayWorld::spawn_controller`] 分配。
    pub fn new(id: Entity) -> Self {
        Self {
            id,
            state: PlayerState::new(id),
        }
    }

    /// 控制器实体句柄。
    pub fn id(&self) -> Entity {
        self.id
    }

    /// 玩家状态引用。
    pub fn state(&self) -> &PlayerState {
        &self.state
    }

    /// 从存档恢复分数（存档恢复用）。
    pub(crate) fn set_score(&mut self, score: u32) {
        self.state.set_score(score);
    }
}

/// 游戏模式：注入玩法规则的薄配置，不含具体玩法实现。
#[derive(Debug, Clone, PartialEq)]
pub struct GameMode {
    /// 重生点（厘米，Z-up）。
    pub spawn_point: Vec3,
    /// 达到该分数视为获胜；0 表示不设上限。
    pub score_to_win: u32,
    /// 是否启用死亡后重生。
    pub respawn_enabled: bool,
    /// 默认 Pawn 生命上限。
    pub default_max_health: f32,
}

impl Default for GameMode {
    fn default() -> Self {
        Self {
            spawn_point: Vec3::ZERO,
            score_to_win: 0,
            respawn_enabled: true,
            default_max_health: 100.0,
        }
    }
}

/// 玩法事件：供上层（HUD、脚本、统计）订阅，引擎不解释其表现。
#[derive(Debug, Clone, PartialEq)]
pub enum GameplayEvent {
    /// Pawn 已生成。
    PawnSpawned { pawn: Entity, id: PawnId },
    /// 控制器占有 Pawn。
    PawnPossessed { controller: Entity, pawn: Entity },
    /// Pawn 死亡。
    PawnDied {
        pawn: Entity,
        killer: Option<Entity>,
    },
    /// Pawn 重生。
    PawnRespawned { pawn: Entity, at: Vec3 },
    /// 玩家得分。
    Scored {
        controller: Entity,
        points: u32,
        total: u32,
    },
    /// 达到获胜分数。
    MatchWon { controller: Entity, score: u32 },
}

/// 输入动作到控制器行为的映射条目。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControllerAction {
    /// 移动（双轴动作值）。
    Move,
    /// 视角（双轴动作值）。
    Look,
    /// 开火（数字动作值）。
    Fire,
    /// 跳跃（数字动作值）。
    Jump,
}

/// 游戏玩法世界：在 ECS 世界之上管理生成、占有、重生、计分与输入路由。
pub struct GameplayWorld {
    world: mir_ecs::World,
    mode: GameMode,
    controllers: Vec<PlayerController>,
    next_pawn_id: u64,
    actions: Vec<(String, ControllerAction)>,
}

impl GameplayWorld {
    /// 创建空玩法世界。
    pub fn new(world: mir_ecs::World, mode: GameMode) -> Self {
        Self {
            world,
            mode,
            controllers: Vec::new(),
            next_pawn_id: 0,
            actions: Vec::new(),
        }
    }

    /// 底层 ECS 世界引用。
    pub fn world(&self) -> &mir_ecs::World {
        &self.world
    }

    /// 底层 ECS 世界可变引用。
    pub fn world_mut(&mut self) -> &mut mir_ecs::World {
        &mut self.world
    }

    /// 游戏模式引用。
    pub fn mode(&self) -> &GameMode {
        &self.mode
    }

    /// 所有玩家控制器（只读）。
    pub fn controllers(&self) -> &[PlayerController] {
        &self.controllers
    }

    /// 所有玩家控制器（可变，供存档恢复）。
    pub fn controllers_mut(&mut self) -> &mut [PlayerController] {
        &mut self.controllers
    }

    /// 注册输入动作到控制器行为。
    pub fn bind_action(&mut self, action_name: impl Into<String>, behavior: ControllerAction) {
        self.actions.push((action_name.into(), behavior));
    }

    /// 生成一个控制器，返回其实体句柄。
    pub fn spawn_controller(&mut self) -> Entity {
        let id = self.world.spawn();
        self.controllers.push(PlayerController::new(id));
        id
    }

    /// 生成一个 Pawn 并返回句柄与生成事件。
    pub fn spawn_pawn(&mut self) -> Result<(Entity, GameplayEvent)> {
        let pawn_id = PawnId::new(self.next_pawn_id);
        self.next_pawn_id += 1;
        let pawn = Pawn::new(pawn_id, self.mode.default_max_health);
        let entity = self.world.spawn();
        self.world.insert(entity, pawn)?;
        Ok((
            entity,
            GameplayEvent::PawnSpawned {
                pawn: entity,
                id: pawn_id,
            },
        ))
    }

    fn controller_index(&self, controller: Entity) -> Result<usize> {
        self.controllers
            .iter()
            .position(|entry| entry.id() == controller)
            .ok_or(GameplayError::UnknownController(controller))
    }

    /// 占有：控制器绑定到 Pawn，返回占有事件。
    pub fn possess(&mut self, controller: Entity, pawn: Entity) -> Result<GameplayEvent> {
        let index = self.controller_index(controller)?;
        if self.world.get::<Pawn>(pawn).is_none() {
            return Err(GameplayError::UnknownPawn(pawn));
        }
        self.controllers[index].state.possessed = Some(pawn);
        Ok(GameplayEvent::PawnPossessed { controller, pawn })
    }

    /// 查询控制器当前占有的 Pawn。
    pub fn possessed_pawn(&self, controller: Entity) -> Result<Entity> {
        let index = self.controller_index(controller)?;
        self.controllers[index]
            .state()
            .possessed()
            .ok_or(GameplayError::NoPawn(controller))
    }

    /// 对占有的 Pawn 施加伤害；致死时按游戏模式决定是否重生。
    pub fn damage(
        &mut self,
        controller: Entity,
        amount: f32,
        killer: Option<Entity>,
    ) -> Result<Vec<GameplayEvent>> {
        let pawn = self.possessed_pawn(controller)?;
        let mut events = Vec::new();
        let died = {
            let mut component = self
                .world
                .get_mut::<Pawn>(pawn)
                .ok_or(GameplayError::NoPawn(controller))?;
            component.apply_damage(amount)
        };
        if died {
            events.push(GameplayEvent::PawnDied { pawn, killer });
            if self.mode.respawn_enabled {
                events.push(self.respawn(controller)?);
            }
        }
        Ok(events)
    }

    /// 重生占有的 Pawn：重置生命并回到出生点。
    pub fn respawn(&mut self, controller: Entity) -> Result<GameplayEvent> {
        let pawn = self.possessed_pawn(controller)?;
        {
            let mut component = self
                .world
                .get_mut::<Pawn>(pawn)
                .ok_or(GameplayError::NoPawn(controller))?;
            component.reset();
        }
        let at = self.mode.spawn_point;
        Ok(GameplayEvent::PawnRespawned { pawn, at })
    }

    /// 给玩家计分；达到目标分数时附带获胜事件。
    pub fn award_score(&mut self, controller: Entity, points: u32) -> Result<Vec<GameplayEvent>> {
        let index = self.controller_index(controller)?;
        self.controllers[index].state.award(points);
        let total = self.controllers[index].state().score();
        let mut events = vec![GameplayEvent::Scored {
            controller,
            points,
            total,
        }];
        if self.mode.score_to_win > 0 && total >= self.mode.score_to_win {
            events.push(GameplayEvent::MatchWon {
                controller,
                score: total,
            });
        }
        Ok(events)
    }

    /// 路由输入动作：返回该动作对应的控制器行为；未映射返回错误。
    pub fn route_action(&self, action_name: &str) -> Result<ControllerAction> {
        self.actions
            .iter()
            .find(|(name, _)| name == action_name)
            .map(|(_, behavior)| *behavior)
            .ok_or_else(|| GameplayError::UnmappedAction(action_name.to_string()))
    }

    /// 便捷：从 [`ActionValue`] 判断数字动作是否处于激活态。
    pub fn action_active(value: ActionValue) -> bool {
        value.as_bool()
    }
}
