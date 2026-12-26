//! 游戏框架薄层（M7）：游戏模式、玩家状态、控制器与 Pawn 对应物。
//!
//! 引擎只承载通用流程（生成、占有、重生、计分、输入路由），
//! 具体玩法规则由上层注入（未来由 C# 脚本实现，见 README §9.12）。
//! 不模拟 UE 的继承树；对象以 struct/enum + 世代句柄表达（ADR-0002）。

#![forbid(unsafe_code)]

mod framework;
mod hud;
mod save;

pub use framework::{
    ControllerAction, GameMode, GameplayError, GameplayEvent, GameplayWorld, Pawn, PawnId,
    PawnLife, PlayerController, PlayerState, Result,
};
pub use hud::HudState;
pub use save::{PawnSnapshot, PlayerSnapshot, SaveError, SaveGame, default_slot};

#[cfg(test)]
mod tests {
    use super::*;
    use mir_input::{ActionValue, Binding, InputAction, InputMappingContext};
    use mir_math::Vec2;

    fn world() -> GameplayWorld {
        GameplayWorld::new(
            mir_ecs::World::new(),
            GameMode {
                spawn_point: mir_math::Vec3::new(100.0, 0.0, 0.0),
                score_to_win: 10,
                respawn_enabled: true,
                default_max_health: 50.0,
            },
        )
    }

    #[test]
    fn spawn_and_possess_lifecycle() {
        let mut game = world();
        let controller = game.spawn_controller();
        let (pawn, spawned) = game.spawn_pawn().unwrap();
        assert!(matches!(spawned, GameplayEvent::PawnSpawned { id, .. } if id == PawnId::new(0)));

        let possessed = game.possess(controller, pawn).unwrap();
        assert_eq!(possessed, GameplayEvent::PawnPossessed { controller, pawn });
        assert_eq!(game.possessed_pawn(controller).unwrap(), pawn);

        let pawn_component = game.world().get::<Pawn>(pawn).unwrap();
        assert_eq!(pawn_component.health(), 50.0);
        assert_eq!(pawn_component.life(), PawnLife::Alive);
    }

    #[test]
    fn damage_death_and_respawn() {
        let mut game = world();
        let controller = game.spawn_controller();
        let (pawn, _) = game.spawn_pawn().unwrap();
        game.possess(controller, pawn).unwrap();

        let events = game.damage(controller, 20.0, None).unwrap();
        assert!(events.is_empty(), "未致死不产生事件");
        assert_eq!(game.world().get::<Pawn>(pawn).unwrap().health(), 30.0);

        let events = game.damage(controller, 40.0, Some(controller)).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[0],
            GameplayEvent::PawnDied {
                pawn,
                killer: Some(controller)
            }
        );
        assert!(matches!(
            events[1],
            GameplayEvent::PawnRespawned { pawn: p, at } if p == pawn && at.x == 100.0
        ));
        let component = game.world().get::<Pawn>(pawn).unwrap();
        assert_eq!(component.health(), 50.0);
        assert_eq!(component.life(), PawnLife::Alive);
    }

    #[test]
    fn scoring_and_win_event() {
        let mut game = world();
        let controller = game.spawn_controller();
        let first = game.award_score(controller, 4).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(
            first[0],
            GameplayEvent::Scored {
                controller,
                points: 4,
                total: 4
            }
        );

        let second = game.award_score(controller, 6).unwrap();
        assert_eq!(second.len(), 2);
        assert_eq!(
            second[1],
            GameplayEvent::MatchWon {
                controller,
                score: 10
            }
        );
    }

    #[test]
    fn input_routing_from_mapping_context() {
        let mut game = world();
        game.bind_action("move", ControllerAction::Move);
        game.bind_action("fire", ControllerAction::Fire);

        let mut mapping = InputMappingContext::new();
        mapping.add_action(
            InputAction::new("move", mir_input::ActionKind::Axis2D).with_binding(
                Binding::KeyPair {
                    negative: mir_input::KeyCode::A,
                    positive: mir_input::KeyCode::D,
                },
            ),
        );
        let mut input = mir_input::InputState::default();
        input.press(mir_input::KeyCode::D);

        let behavior = game.route_action("move").unwrap();
        assert_eq!(behavior, ControllerAction::Move);
        let value = mapping.value("move", &input);
        assert_eq!(value.as_axis2d(), Vec2::new(1.0, 0.0));

        assert!(matches!(
            game.route_action("unknown"),
            Err(GameplayError::UnmappedAction(_))
        ));
        assert!(GameplayWorld::action_active(ActionValue::Bool(true)));
        assert!(!GameplayWorld::action_active(ActionValue::Axis(0.0)));
    }

    #[test]
    fn operations_on_missing_controller_or_pawn_fail() {
        let mut game = world();
        let controller = game.spawn_controller();
        assert_eq!(
            game.possessed_pawn(controller),
            Err(GameplayError::NoPawn(controller))
        );

        // 一个未注册的控制器句柄（用新世界生成的实体模拟）。
        let stray = game.world_mut().spawn();
        assert!(matches!(
            game.award_score(stray, 1),
            Err(GameplayError::UnknownController(_))
        ));

        assert_eq!(
            game.possess(controller, stray),
            Err(GameplayError::UnknownPawn(stray))
        );
        assert_eq!(
            game.possessed_pawn(controller),
            Err(GameplayError::NoPawn(controller))
        );
    }
}
