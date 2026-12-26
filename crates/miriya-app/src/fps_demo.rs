//! M7 FPS 闭环演示：移动/射击/死亡/重开的 Rust 侧骨架。
//!
//! 复用 `mir-gameplay` 的通用流程与 `mir-input` 的语义动作映射；
//! 不写具体玩法规则进引擎——这里的数值仅用于演示闭环，
//! 由应用层注入，未来由 C# 脚本替代（README §9.12）。

use std::time::Duration;

use miriya_engine::gameplay::{
    ControllerAction, GameMode, GameplayWorld, HudState, Pawn, SaveGame,
};
use miriya_engine::input::{
    ActionKind, BOOST_ACTION, Binding, DAMAGE_ACTION, FIRE_ACTION, InputAction,
    InputMappingContext, KeyCode, LOOK_ACTION, MOVE_ACTION, Modifier, MouseButton, RESPAWN_ACTION,
    VERTICAL_ACTION, Vec2Axis,
};
use miriya_engine::math::Vec3;

/// FPS 演示状态机：持有玩法世界、动作映射与最小 HUD 状态。
pub struct FpsDemo {
    game: GameplayWorld,
    controller: miriya_engine::ecs::Entity,
    target: miriya_engine::ecs::Entity,
    ammo: u32,
    fire_cooldown: Duration,
    hud: HudState,
    hud_dirty: bool,
    /// headless / 测试模式关闭存档读写，避免修改用户目录。
    persistence_enabled: bool,
}

impl FpsDemo {
    /// 创建演示：注册 WASD 移动、鼠标视角、左键开火、F 受击、R 重开动作。
    pub fn new() -> Self {
        Self::with_persistence(true)
    }

    /// 创建不读写用户存档的演示实例（headless 与单元测试使用）。
    pub fn without_persistence() -> Self {
        Self::with_persistence(false)
    }

    fn with_persistence(persistence_enabled: bool) -> Self {
        let mut game = GameplayWorld::new(
            miriya_engine::ecs::World::new(),
            GameMode {
                spawn_point: Vec3::ZERO,
                score_to_win: 0,
                respawn_enabled: true,
                default_max_health: 100.0,
            },
        );
        let controller = game.spawn_controller();
        let (player, _) = game.spawn_pawn().expect("创建玩家 Pawn 失败");
        let (target, _) = game.spawn_pawn().expect("创建目标 Pawn 失败");
        game.possess(controller, player)
            .expect("占有玩家 Pawn 失败");
        game.bind_action(MOVE_ACTION, ControllerAction::Move);
        game.bind_action(LOOK_ACTION, ControllerAction::Look);
        game.bind_action(FIRE_ACTION, ControllerAction::Fire);

        let hud = HudState::capture(&game, 30);
        Self {
            game,
            controller,
            target,
            ammo: 30,
            fire_cooldown: Duration::ZERO,
            hud,
            hud_dirty: true,
            persistence_enabled,
        }
    }

    /// 在引擎上下文中注册语义动作映射。
    pub fn register_actions(&self, mapping: &mut InputMappingContext) {
        mapping.add_action(
            InputAction::new(MOVE_ACTION, ActionKind::Axis2D)
                .with_binding(Binding::KeyPair {
                    negative: KeyCode::A,
                    positive: KeyCode::D,
                })
                .with_binding(Binding::KeyPair {
                    negative: KeyCode::S,
                    positive: KeyCode::W,
                }),
        );
        mapping.add_action(
            InputAction::new(LOOK_ACTION, ActionKind::Axis2D)
                .with_binding(Binding::MouseDelta(Vec2Axis::X))
                .with_binding(Binding::MouseDelta(Vec2Axis::Y)),
        );
        mapping.add_action(
            InputAction::new(FIRE_ACTION, ActionKind::Digital)
                .with_binding(Binding::Mouse(MouseButton::Left)),
        );
        mapping.add_action(
            InputAction::new(VERTICAL_ACTION, ActionKind::Axis).with_binding(Binding::KeyPair {
                negative: KeyCode::Q,
                positive: KeyCode::E,
            }),
        );
        mapping.add_action(
            InputAction::new(BOOST_ACTION, ActionKind::Digital)
                .with_binding(Binding::Key(KeyCode::ShiftLeft))
                .with_binding(Binding::Key(KeyCode::ShiftRight)),
        );
        mapping.add_action(
            InputAction::new(DAMAGE_ACTION, ActionKind::Digital)
                .with_binding(Binding::Key(KeyCode::F))
                .with_modifier(Modifier::Tap),
        );
        mapping.add_action(
            InputAction::new(RESPAWN_ACTION, ActionKind::Digital)
                .with_binding(Binding::Key(KeyCode::R))
                .with_modifier(Modifier::Tap),
        );
    }

    /// 玩家 Pawn 句柄。
    pub fn player(&self) -> miriya_engine::ecs::Entity {
        self.game.controllers()[0]
            .state()
            .possessed()
            .expect("玩家应已占有 Pawn")
    }

    /// 每帧推进闭环：`dt` 用于开火冷却；开火命中目标得分，F 受击死亡，R 重开。
    ///
    /// 返回本帧需要上层展示的 HUD 文本（发生变化时）。
    pub fn update(
        &mut self,
        mapping: &InputMappingContext,
        input: &miriya_engine::input::InputState,
        dt: f32,
    ) -> Option<String> {
        self.fire_cooldown = self
            .fire_cooldown
            .checked_sub(Duration::from_secs_f32(dt.max(0.0)))
            .unwrap_or(Duration::ZERO);

        let fire = self.game.route_action(FIRE_ACTION).is_ok()
            && mapping.is_active(FIRE_ACTION, input)
            && self.fire_cooldown.is_zero()
            && self.ammo > 0;
        if fire {
            self.fire_cooldown = Duration::from_millis(150);
            self.ammo -= 1;
            let target_alive = self
                .game
                .world()
                .get::<Pawn>(self.target)
                .is_some_and(|pawn| pawn.is_alive());
            if target_alive {
                self.hit_target();
            }
            self.hud_dirty = true;
        }

        // F：玩家受致命伤 → 死亡（不自动重生，重开由 R 控制）；R：重生（重开）。
        if mapping.is_active(DAMAGE_ACTION, input) {
            let player = self.player();
            if let Some(mut pawn) = self.game.world_mut().get_mut::<Pawn>(player) {
                pawn.apply_damage(1000.0);
            }
            self.hud_dirty = true;
        }
        if mapping.is_active(RESPAWN_ACTION, input) {
            let _ = self.game.respawn(self.controller);
            self.ammo = 30;
            self.hud_dirty = true;
        }

        self.refresh_hud();
        if self.hud_dirty {
            self.hud_dirty = false;
            Some(self.hud.as_line())
        } else {
            None
        }
    }

    fn hit_target(&mut self) {
        let died = {
            let mut pawn = match self.game.world_mut().get_mut::<Pawn>(self.target) {
                Some(pawn) => pawn,
                None => return,
            };
            pawn.apply_damage(100.0)
        };
        if died {
            let events = self
                .game
                .award_score(self.controller, 1)
                .unwrap_or_default();
            for event in &events {
                self.hud.set_last_event(event);
            }
            if let Some(mut pawn) = self.game.world_mut().get_mut::<Pawn>(self.target) {
                pawn.reset();
            }
        }
    }

    fn refresh_hud(&mut self) {
        let next = HudState::capture(&self.game, self.ammo);
        if next != self.hud {
            let last_event = self.hud.last_event.clone();
            self.hud = next;
            self.hud.last_event = last_event;
        }
    }

    /// 保存当前状态到默认槽位（创建目录；失败仅报告不中断游戏）。
    pub fn save_slot(&self) {
        if !self.persistence_enabled {
            return;
        }
        let path = miriya_engine::gameplay::default_slot();
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            eprintln!("[HUD] 创建存档目录失败：{error}");
            return;
        }
        let save = SaveGame::capture(&self.game);
        if let Err(error) = save.save_to_file(&path) {
            eprintln!("[HUD] 存档失败：{error}");
        }
    }

    /// 尝试从默认槽位恢复状态；无存档时静默跳过。
    pub fn load_slot(&mut self) {
        if !self.persistence_enabled {
            return;
        }
        let path = miriya_engine::gameplay::default_slot();
        match SaveGame::load_from_file(&path) {
            Ok(save) => save.apply(&mut self.game),
            Err(error) => eprintln!("[HUD] 读取存档跳过：{error}"),
        }
    }
}

impl Default for FpsDemo {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_actions_exposes_move_look_fire() {
        let demo = FpsDemo::new();
        let mut mapping = InputMappingContext::new();
        demo.register_actions(&mut mapping);
        let mut input = miriya_engine::input::InputState::default();
        input.press(KeyCode::W);
        input.press_mouse(MouseButton::Left);
        assert_eq!(mapping.axis2d(MOVE_ACTION, &input).y, 1.0);
        assert!(mapping.is_active(FIRE_ACTION, &input));
    }

    #[test]
    fn fire_scores_and_reloads_target() {
        let mut demo = FpsDemo::without_persistence();
        let mut mapping = InputMappingContext::new();
        demo.register_actions(&mut mapping);
        let mut input = miriya_engine::input::InputState::default();
        input.press_mouse(MouseButton::Left);
        let line = demo.update(&mapping, &input, 0.2).expect("开火应更新 HUD");
        assert!(line.contains("AMMO: 29"));
        assert!(line.contains("SCORE: 1"));
        assert!(
            demo.game
                .world()
                .get::<Pawn>(demo.target)
                .is_some_and(|pawn| pawn.is_alive())
        );
    }

    #[test]
    fn death_and_respawn_closed_loop() {
        let mut demo = FpsDemo::without_persistence();
        let mut mapping = InputMappingContext::new();
        demo.register_actions(&mut mapping);
        let mut input = miriya_engine::input::InputState::default();
        input.press(KeyCode::F);
        demo.update(&mapping, &input, 0.016);
        assert_eq!(demo.hud.status, "DEAD");

        input.release(KeyCode::F);
        input.end_frame();
        input.press(KeyCode::R);
        demo.update(&mapping, &input, 0.016);
        assert_eq!(demo.hud.status, "ALIVE");
        assert_eq!(demo.hud.ammo, "AMMO: 30");
    }
}
