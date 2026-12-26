//! 最小单槽位存档：复用 `mir-serialize` 的版本化快照头与 postcard 负载。
//!
//! 只序列化可重建的数值状态（玩家分数、Pawn 生命与位置），
//! 不序列化 ECS 世代句柄、不序列化托管对象图（README §9.13）。
//! 槽位/多版本迁移留待后续；本模块满足"保存/加载一次闭环"。

use std::path::{Path, PathBuf};

use mir_math::Vec3;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::framework::{GameplayWorld, Pawn, PawnId, PlayerState};

/// schema 哈希：存档字段布局变化时更新，触发版本校验失败而非静默误读。
const SAVE_SCHEMA_HASH: u32 = 0x4D37_0001;

/// 存档错误。
#[derive(Debug, Error)]
pub enum SaveError {
    /// 快照编解码失败。
    #[error("存档编解码失败：{0}")]
    Serialize(#[from] mir_serialize::SerializeError),
    /// 文件 IO 失败。
    #[error("存档 IO 失败：{0}")]
    Io(#[from] std::io::Error),
    /// 存档中没有可重建的玩家状态。
    #[error("存档数据为空或无有效玩家状态")]
    Empty,
}

/// 存档便捷结果类型。
pub type Result<T> = std::result::Result<T, SaveError>;

/// 单个 Pawn 的可存档状态。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PawnSnapshot {
    pub id: PawnId,
    pub health: f32,
    pub max_health: f32,
    pub alive: bool,
    /// 位置（厘米，Z-up）；M7 最小实现用零向量占位，由上层填充。
    pub position: Vec3,
}

/// 单个玩家的可存档状态。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerSnapshot {
    pub score: u32,
    pub possessed: Option<PawnId>,
}

/// 存档负载。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveGame {
    pub players: Vec<PlayerSnapshot>,
    pub pawns: Vec<PawnSnapshot>,
}

impl SaveGame {
    /// 从游戏世界抽取可存档状态。
    pub fn capture(world: &GameplayWorld) -> Self {
        let pawns: Vec<PawnSnapshot> = world
            .world()
            .entities()
            .into_iter()
            .filter_map(|entity| {
                world.world().get::<Pawn>(entity).map(|pawn| PawnSnapshot {
                    id: pawn.id(),
                    health: pawn.health(),
                    max_health: pawn.max_health(),
                    alive: pawn.is_alive(),
                    position: Vec3::ZERO,
                })
            })
            .collect();

        let players = world
            .controllers()
            .iter()
            .map(|controller| {
                let state: &PlayerState = controller.state();
                let possessed = state
                    .possessed()
                    .and_then(|entity| world.world().get::<Pawn>(entity).map(|pawn| pawn.id()));
                PlayerSnapshot {
                    score: state.score(),
                    possessed,
                }
            })
            .collect();

        Self { players, pawns }
    }

    /// 把存档状态写回游戏世界（按 PawnId 匹配；不存在的 Pawn 忽略）。
    pub fn apply(&self, world: &mut GameplayWorld) {
        let by_id: Vec<(mir_ecs::Entity, Pawn)> = world
            .world()
            .entities()
            .into_iter()
            .filter_map(|entity| {
                world
                    .world()
                    .get::<Pawn>(entity)
                    .map(|pawn| (entity, pawn.clone()))
            })
            .collect();

        for (entity, pawn) in by_id {
            if let Some(snapshot) = self.pawns.iter().find(|entry| entry.id == pawn.id())
                && let Some(mut slot) = world.world_mut().get_mut::<Pawn>(entity)
            {
                slot.apply_snapshot(snapshot.health, snapshot.alive);
            }
        }

        for (index, controller) in world.controllers_mut().iter_mut().enumerate() {
            if let Some(player) = self.players.get(index) {
                controller.set_score(player.score);
            }
        }
    }

    /// 编码为版本化快照字节。
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        Ok(mir_serialize::encode(self, SAVE_SCHEMA_HASH)?)
    }

    /// 从版本化快照字节解码。
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let save: Self = mir_serialize::decode(bytes, SAVE_SCHEMA_HASH)?;
        if save.players.is_empty() && save.pawns.is_empty() {
            return Err(SaveError::Empty);
        }
        Ok(save)
    }

    /// 写入默认槽位文件。
    pub fn save_to_file(&self, path: &Path) -> Result<()> {
        let bytes = self.to_bytes()?;
        let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
        if let Some(parent) = parent {
            std::fs::create_dir_all(parent)?;
        }
        let temp_name = format!(
            ".{}.tmp",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("save")
        );
        let temp_path = parent
            .map(|dir| dir.join(&temp_name))
            .unwrap_or_else(|| PathBuf::from(&temp_name));
        std::fs::write(&temp_path, &bytes)?;
        if let Err(error) = std::fs::rename(&temp_path, path) {
            let _ = std::fs::remove_file(&temp_path);
            return Err(error.into());
        }
        Ok(())
    }

    /// 从默认槽位文件加载。
    pub fn load_from_file(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::from_bytes(&bytes)
    }
}

/// 默认存档槽位路径（相对工作目录）。
pub fn default_slot() -> PathBuf {
    PathBuf::from("saves/slot1.save")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GameMode, PawnId};

    fn game_with_state() -> GameplayWorld {
        let mut game = GameplayWorld::new(mir_ecs::World::new(), GameMode::default());
        let controller = game.spawn_controller();
        let (pawn, _) = game.spawn_pawn().unwrap();
        game.possess(controller, pawn).unwrap();
        game.damage(controller, 25.0, None).unwrap();
        game.award_score(controller, 3).unwrap();
        game
    }

    #[test]
    fn save_roundtrip_via_bytes() {
        let game = game_with_state();
        let save = SaveGame::capture(&game);
        assert_eq!(save.players[0].score, 3);
        assert_eq!(save.pawns[0].id, PawnId::new(0));
        assert!((save.pawns[0].health - 75.0).abs() < 1e-6);

        let bytes = save.to_bytes().unwrap();
        let restored = SaveGame::from_bytes(&bytes).unwrap();
        assert_eq!(restored, save);
    }

    #[test]
    fn corrupt_bytes_are_rejected() {
        assert!(SaveGame::from_bytes(b"not a snapshot").is_err());
    }

    #[test]
    fn apply_restores_health_and_score() {
        let mut game = game_with_state();
        let pawn = game.controllers()[0].state().possessed().unwrap();

        let mut save = SaveGame::capture(&game);
        save.players[0].score = 42;
        save.pawns[0].health = 10.0;
        save.apply(&mut game);

        assert_eq!(game.controllers()[0].state().score(), 42);
        assert!((game.world().get::<Pawn>(pawn).unwrap().health() - 10.0).abs() < 1e-6);
    }

    #[test]
    fn file_save_replaces_existing_slot_atomically() {
        let dir = std::env::temp_dir().join(format!("miriya-save-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("slot1.save");

        let mut save = SaveGame::capture(&game_with_state());
        save.save_to_file(&path).unwrap();
        save.players[0].score = 9;
        save.save_to_file(&path).unwrap();

        let loaded = SaveGame::load_from_file(&path).unwrap();
        assert_eq!(loaded.players[0].score, 9);
        assert!(!dir.join(".slot1.save.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
