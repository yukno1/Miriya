//! 语义动作定义：动作类型、动作值、物理绑定与修饰器。
//!
//! 复用 [`KeyCode`]/[`MouseButton`] 作为平台无关的物理键位，
//! 上层以动作名查询而非硬编码物理键。

use serde::{Deserialize, Serialize};

use crate::{KeyCode, MouseButton};

/// 动作值类型。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ActionValue {
    /// 数字动作（按下/抬起）。
    Bool(bool),
    /// 单轴动作（-1..1 或鼠标增量）。
    Axis(f32),
    /// 双轴动作（如 WASD 移动）。
    Axis2D(mir_math::Vec2),
}

impl ActionValue {
    /// 取布尔值；非布尔返回 `false`。
    pub fn as_bool(self) -> bool {
        match self {
            Self::Bool(value) => value,
            _ => false,
        }
    }

    /// 取单轴值；非单轴返回 `0.0`。
    pub fn as_axis(self) -> f32 {
        match self {
            Self::Axis(value) => value,
            _ => 0.0,
        }
    }

    /// 取双轴值；非双轴返回零向量。
    pub fn as_axis2d(self) -> mir_math::Vec2 {
        match self {
            Self::Axis2D(value) => value,
            _ => mir_math::Vec2::ZERO,
        }
    }
}

/// 动作的值类型，决定 [`ActionValue`] 的变体与求值方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActionKind {
    /// 数字：任一绑定处于按下沿或按住状态即为 `true`。
    Digital,
    /// 单轴：绑定按键贡献 ±1，鼠标贡献增量，可叠加。
    Axis,
    /// 双轴：X/Y 分量分别由绑定贡献，用于移动/视角。
    Axis2D,
}

/// 双轴分量。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Vec2Axis {
    X,
    Y,
}

/// 物理输入绑定源（平台无关）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Binding {
    /// 单键：数字动作视为按住，轴动作贡献 +1。
    Key(KeyCode),
    /// 单鼠标按钮：语义同按键。
    Mouse(MouseButton),
    /// 双键轴：两键分别贡献 -1/+1，常用于 A/D、左/右箭头。
    KeyPair {
        negative: KeyCode,
        positive: KeyCode,
    },
    /// 鼠标增量轴：视角控制的双轴分量。
    MouseDelta(Vec2Axis),
    /// 组合键：要求修饰键按住时主绑定才生效；数字动作的常见用法。
    Chord { modifier: KeyCode, key: KeyCode },
}

/// 动作修饰器，按声明顺序作用于求值结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Modifier {
    /// 死区：绝对值小于阈值时归零。
    Deadzone(f32),
    /// 取反：值乘以 -1。
    Negate,
    /// 缩放：值乘以系数。
    Scale(f32),
    /// 连击：使用按下沿而非按住状态（数字动作）。
    Tap,
    /// 长按：按键需按住达到指定秒数才为 `true`（数字动作）。
    Hold(f32),
}

/// 一个语义动作的定义：名称、值类型、绑定集合与修饰器。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputAction {
    name: String,
    kind: ActionKind,
    bindings: Vec<Binding>,
    modifiers: Vec<Modifier>,
}

impl InputAction {
    /// 创建一个无绑定的动作。
    pub fn new(name: impl Into<String>, kind: ActionKind) -> Self {
        Self {
            name: name.into(),
            kind,
            bindings: Vec::new(),
            modifiers: Vec::new(),
        }
    }

    /// 追加物理绑定（构建器风格）。
    pub fn with_binding(mut self, binding: Binding) -> Self {
        self.bindings.push(binding);
        self
    }

    /// 追加修饰器（构建器风格）。
    pub fn with_modifier(mut self, modifier: Modifier) -> Self {
        self.modifiers.push(modifier);
        self
    }

    /// 动作名。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 值类型。
    pub fn kind(&self) -> ActionKind {
        self.kind
    }

    /// 物理绑定。
    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// 修饰器。
    pub fn modifiers(&self) -> &[Modifier] {
        &self.modifiers
    }

    pub(crate) fn set_bindings(&mut self, bindings: Vec<Binding>) {
        self.bindings = bindings;
    }

    /// 替换指定槽位的绑定（供键位重绑使用）。
    pub(crate) fn replace_binding(&mut self, index: usize, binding: Binding) {
        self.bindings[index] = binding;
    }
}
