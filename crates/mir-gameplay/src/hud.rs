//! HUD 最小文本接口（M7）：只提供可渲染的文本状态，不含任何 UI 后端。
//!
//! 完整 HUD/菜单属 M11；本模块让 FPS 闭环演示能把血量、分数、状态
//! 以纯文本暴露给上层（终端打印或未来的 UI 控件），不引入 egui/GPUI。

use crate::GameplayEvent;
use crate::framework::{GameplayWorld, Pawn};

/// HUD 状态：一帧内要展示的文本。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudState {
    /// 生命值文本（如 "HP: 75/100"）。
    pub health: String,
    /// 分数文本。
    pub score: String,
    /// 弹药文本（演示计数，玩法规则由上层注入）。
    pub ammo: String,
    /// 状态文本（存活/死亡/获胜）。
    pub status: String,
    /// 最近一次玩法事件的简短描述。
    pub last_event: String,
}

impl HudState {
    /// 从游戏世界抽取 HUD 文本；`ammo` 由上层传入（引擎不定义玩法数值）。
    pub fn capture(world: &GameplayWorld, ammo: u32) -> Self {
        let controller = world.controllers().first();
        let (health, status, score) = match controller {
            Some(controller) => {
                let pawn = controller
                    .state()
                    .possessed()
                    .and_then(|entity| world.world().get::<Pawn>(entity));
                let health = pawn
                    .as_ref()
                    .map(|pawn| format!("HP: {:.0}/{:.0}", pawn.health(), pawn.max_health()))
                    .unwrap_or_else(|| "HP: --".to_string());
                let status = pawn
                    .as_ref()
                    .map(|pawn| {
                        if pawn.is_alive() {
                            "ALIVE".to_string()
                        } else {
                            "DEAD".to_string()
                        }
                    })
                    .unwrap_or_else(|| "NO PAWN".to_string());
                (
                    health,
                    status,
                    format!("SCORE: {}", controller.state().score()),
                )
            }
            None => (
                "HP: --".to_string(),
                "NO PLAYER".to_string(),
                "SCORE: 0".to_string(),
            ),
        };
        Self {
            health,
            score,
            ammo: format!("AMMO: {ammo}"),
            status,
            last_event: String::new(),
        }
    }

    /// 记录最近事件文本。
    pub fn set_last_event(&mut self, event: &GameplayEvent) {
        self.last_event = match event {
            GameplayEvent::PawnSpawned { .. } => "SPAWNED".to_string(),
            GameplayEvent::PawnPossessed { .. } => "POSSESSED".to_string(),
            GameplayEvent::PawnDied { .. } => "DIED".to_string(),
            GameplayEvent::PawnRespawned { .. } => "RESPAWNED".to_string(),
            GameplayEvent::Scored { points, .. } => format!("+{points}"),
            GameplayEvent::MatchWon { .. } => "MATCH WON".to_string(),
        };
    }

    /// 拼接为单行状态文本，便于终端或最小 UI 展示。
    pub fn as_line(&self) -> String {
        let mut line = format!(
            "{} | {} | {} | {}",
            self.health, self.ammo, self.score, self.status
        );
        if !self.last_event.is_empty() {
            line.push_str(&format!(" | {}", self.last_event));
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GameMode;

    #[test]
    fn hud_reflects_world_state() {
        let mut game = GameplayWorld::new(mir_ecs::World::new(), GameMode::default());
        let controller = game.spawn_controller();
        let (pawn, _) = game.spawn_pawn().unwrap();
        game.possess(controller, pawn).unwrap();
        game.damage(controller, 30.0, None).unwrap();

        let hud = HudState::capture(&game, 12);
        assert_eq!(hud.health, "HP: 70/100");
        assert_eq!(hud.ammo, "AMMO: 12");
        assert_eq!(hud.status, "ALIVE");
        assert!(hud.as_line().contains("SCORE: 0"));
    }
}
