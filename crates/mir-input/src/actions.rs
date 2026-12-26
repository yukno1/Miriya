//! 内置动作名常量：示例玩法与 `mir-gameplay` 路由共用同一份名称，避免字符串漂移。

/// 双轴移动动作（X 左右、Y 前后）。
pub const MOVE_ACTION: &str = "move";
/// 双轴视角动作（鼠标增量）。
pub const LOOK_ACTION: &str = "look";
/// 数字开火动作。
pub const FIRE_ACTION: &str = "fire";
/// 单轴垂直移动动作（Q/E）。
pub const VERTICAL_ACTION: &str = "vertical";
/// 数字加速动作（Shift）。
pub const BOOST_ACTION: &str = "boost";
/// 数字受击/致命伤动作（F，Tap）。
pub const DAMAGE_ACTION: &str = "damage";
/// 数字重生动作（R，Tap）。
pub const RESPAWN_ACTION: &str = "respawn";
