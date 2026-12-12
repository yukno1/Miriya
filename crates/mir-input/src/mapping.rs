//! 输入映射上下文：按动作名求值、键位重绑与 TOML 持久化。
//!
//! 求值输入是 [`InputState`]（原始设备状态），不直接消费窗口事件。
//! 每帧先调用 [`InputMappingContext::tick`] 推进长按计时，再按需 `value` 查询。
//! 暂停/失焦时通过 [`InputMappingContext::set_enabled`] 关闭，所有动作返回零值，
//! 避免输入穿透。多个上下文可通过 `priority` 表达 UI 捕获优先级，由调用方按序裁决。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::action::{ActionKind, ActionValue, Binding, InputAction, Modifier, Vec2Axis};
use crate::{InputState, KeyCode};

/// 输入映射错误。
#[derive(Debug, Error, PartialEq)]
pub enum InputError {
    /// 请求的动作不存在。
    #[error("输入动作 {0} 未注册")]
    UnknownAction(String),
    /// 重绑槽位越界。
    #[error("动作 {action} 的绑定槽位 {index} 越界（共 {len} 个）")]
    RebindOutOfRange {
        action: String,
        index: usize,
        len: usize,
    },
    /// TOML 序列化失败。
    #[error("输入配置 TOML 序列化失败：{0}")]
    Toml(#[from] toml::ser::Error),
    /// TOML 反序列化失败。
    #[error("输入配置 TOML 解析失败：{0}")]
    TomlDe(#[from] toml::de::Error),
}

/// 输入映射便捷结果类型。
pub type Result<T> = std::result::Result<T, InputError>;

/// 单个动作的可持久化绑定配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionBindingConfig {
    pub name: String,
    pub kind: ActionKind,
    pub bindings: Vec<Binding>,
    #[serde(default)]
    pub modifiers: Vec<Modifier>,
}

/// 可持久化到 TOML 的键位配置。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InputBindingsConfig {
    /// 配置格式版本，便于后续迁移。
    pub version: u32,
    pub actions: Vec<ActionBindingConfig>,
}

impl InputBindingsConfig {
    /// 序列化为 TOML 文本。
    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string(self)?)
    }

    /// 从 TOML 文本解析。
    pub fn from_toml(text: &str) -> Result<Self> {
        Ok(toml::from_str(text)?)
    }
}

/// 输入映射上下文：持有一组语义动作并求值。
#[derive(Debug, Clone)]
pub struct InputMappingContext {
    actions: Vec<InputAction>,
    indices: HashMap<String, usize>,
    /// 暂停/失焦时关闭，所有动作返回零值。
    enabled: bool,
    /// UI 捕获优先级，数值越大越优先；由调用方裁决多个上下文。
    priority: u32,
    /// 长按计时器（动作名 → 已按住秒数）。
    hold_timers: HashMap<String, f32>,
}

impl Default for InputMappingContext {
    fn default() -> Self {
        Self {
            actions: Vec::new(),
            indices: HashMap::new(),
            enabled: true,
            priority: 0,
            hold_timers: HashMap::new(),
        }
    }
}

impl InputMappingContext {
    /// 创建空上下文。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册动作；同名动作会被替换。
    pub fn add_action(&mut self, action: InputAction) {
        if let Some(&index) = self.indices.get(action.name()) {
            self.actions[index] = action;
        } else {
            self.indices
                .insert(action.name().to_string(), self.actions.len());
            self.actions.push(action);
        }
    }

    /// 每帧推进长按计时（在读取动作值之前调用）。
    ///
    /// 上下文关闭时清空计时，重新启用后不会残留旧状态。
    pub fn tick(&mut self, input: &InputState, dt: f32) {
        if !self.enabled {
            self.hold_timers.clear();
            return;
        }
        let dt = dt.max(0.0);
        let actions = &self.actions;
        let names: Vec<String> = actions
            .iter()
            .filter(|action| {
                action
                    .modifiers()
                    .iter()
                    .any(|modifier| matches!(modifier, Modifier::Hold(_)))
            })
            .map(|action| action.name().to_string())
            .collect();
        for name in names {
            let index = self.indices[&name];
            let action = &actions[index];
            let held = action.bindings().iter().any(|binding| match binding {
                Binding::Key(code) => input.is_down(*code),
                Binding::Mouse(button) => input.is_mouse_down(*button),
                Binding::Chord { modifier, key } => input.is_down(*modifier) && input.is_down(*key),
                Binding::KeyPair { .. } | Binding::MouseDelta(_) => false,
            });
            if held {
                let timer = self.hold_timers.entry(name).or_insert(0.0);
                *timer += dt;
            } else {
                self.hold_timers.remove(&name);
            }
        }
    }

    /// 开启或关闭求值（暂停/失焦时关闭）。
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.hold_timers.clear();
        }
    }

    /// 当前是否启用。
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// 设置 UI 捕获优先级。
    pub fn set_priority(&mut self, priority: u32) {
        self.priority = priority;
    }

    /// 当前优先级。
    pub fn priority(&self) -> u32 {
        self.priority
    }

    /// 求值指定动作；未注册或上下文关闭时返回该类型的零值。
    pub fn value(&self, name: &str, input: &InputState) -> ActionValue {
        let Some(&index) = self.indices.get(name) else {
            return ActionValue::Bool(false);
        };
        if !self.enabled {
            return zero_value(self.actions[index].kind());
        }
        self.evaluate(&self.actions[index], input)
    }

    /// 求值指定动作并取布尔值（数字动作快捷方式）。
    pub fn is_active(&self, name: &str, input: &InputState) -> bool {
        self.value(name, input).as_bool()
    }

    /// 求值指定动作并取单轴值。
    pub fn axis(&self, name: &str, input: &InputState) -> f32 {
        self.value(name, input).as_axis()
    }

    /// 求值指定动作并取双轴值。
    pub fn axis2d(&self, name: &str, input: &InputState) -> mir_math::Vec2 {
        self.value(name, input).as_axis2d()
    }

    /// 重绑指定动作的某个绑定槽位。
    pub fn rebind(&mut self, name: &str, index: usize, binding: Binding) -> Result<()> {
        let action_index = *self
            .indices
            .get(name)
            .ok_or_else(|| InputError::UnknownAction(name.to_string()))?;
        let action = &mut self.actions[action_index];
        if index >= action.bindings().len() {
            return Err(InputError::RebindOutOfRange {
                action: name.to_string(),
                index,
                len: action.bindings().len(),
            });
        }
        action.replace_binding(index, binding);
        Ok(())
    }

    /// 导出当前绑定为可持久化配置。
    pub fn to_config(&self) -> InputBindingsConfig {
        InputBindingsConfig {
            version: 1,
            actions: self
                .actions
                .iter()
                .map(|action| ActionBindingConfig {
                    name: action.name().to_string(),
                    kind: action.kind(),
                    bindings: action.bindings().to_vec(),
                    modifiers: action.modifiers().to_vec(),
                })
                .collect(),
        }
    }

    /// 从配置恢复绑定（只更新类型匹配的已注册动作，忽略未知动作）。
    pub fn load_config(&mut self, config: &InputBindingsConfig) {
        for entry in &config.actions {
            let Some(&index) = self.indices.get(&entry.name) else {
                continue;
            };
            let action = &mut self.actions[index];
            if action.kind() == entry.kind {
                action.set_bindings(entry.bindings.clone());
            }
        }
        self.hold_timers.clear();
    }

    fn evaluate(&self, action: &InputAction, input: &InputState) -> ActionValue {
        match action.kind() {
            ActionKind::Digital => ActionValue::Bool(self.eval_digital(action, input)),
            ActionKind::Axis => ActionValue::Axis(self.eval_axis(action, input)),
            ActionKind::Axis2D => ActionValue::Axis2D(self.eval_axis2d(action, input)),
        }
    }

    fn eval_digital(&self, action: &InputAction, input: &InputState) -> bool {
        let use_tap = action
            .modifiers()
            .iter()
            .any(|modifier| matches!(modifier, Modifier::Tap));
        let active = action.bindings().iter().any(|binding| match binding {
            Binding::Key(code) => {
                if use_tap {
                    input.just_pressed(*code)
                } else {
                    input.is_down(*code)
                }
            }
            Binding::Mouse(button) => {
                if use_tap {
                    input.just_mouse_pressed(*button)
                } else {
                    input.is_mouse_down(*button)
                }
            }
            Binding::Chord { modifier, key } => input.is_down(*modifier) && input.is_down(*key),
            Binding::KeyPair { .. } | Binding::MouseDelta(_) => false,
        });

        if let Some(threshold) = action
            .modifiers()
            .iter()
            .find_map(|modifier| match modifier {
                Modifier::Hold(seconds) => Some(*seconds),
                _ => None,
            })
        {
            return active
                && self
                    .hold_timers
                    .get(action.name())
                    .is_some_and(|elapsed| *elapsed >= threshold);
        }

        active
    }

    fn eval_axis(&self, action: &InputAction, input: &InputState) -> f32 {
        let mut value = 0.0;
        for binding in action.bindings() {
            value += match binding {
                Binding::Key(code) => bool_to_f32(input.is_down(*code)),
                Binding::Mouse(button) => bool_to_f32(input.is_mouse_down(*button)),
                Binding::KeyPair { negative, positive } => pair_value(*negative, *positive, input),
                Binding::MouseDelta(axis) => match axis {
                    Vec2Axis::X => input.mouse_delta().x,
                    Vec2Axis::Y => input.mouse_delta().y,
                },
                Binding::Chord { modifier, key } => {
                    bool_to_f32(input.is_down(*modifier) && input.is_down(*key))
                }
            };
        }
        apply_modifiers(action.modifiers(), value)
    }

    fn eval_axis2d(&self, action: &InputAction, input: &InputState) -> mir_math::Vec2 {
        let mut value = mir_math::Vec2::ZERO;
        let mut pair_index = 0;
        for binding in action.bindings() {
            match binding {
                // 双轴中 KeyPair 按声明顺序映射：第 1 个贡献 X，第 2 个贡献 Y（如 A/D 然后 S/W）。
                Binding::KeyPair { negative, positive } => {
                    let pair = pair_value(*negative, *positive, input);
                    if pair_index == 0 {
                        value.x = pair;
                    } else if pair_index == 1 {
                        value.y = pair;
                    }
                    pair_index += 1;
                }
                Binding::MouseDelta(Vec2Axis::X) => value.x += input.mouse_delta().x,
                Binding::MouseDelta(Vec2Axis::Y) => value.y += input.mouse_delta().y,
                // 单键/鼠标/组合键在 Axis2D 中无明确轴向语义，忽略。
                Binding::Key(_) | Binding::Mouse(_) | Binding::Chord { .. } => {}
            }
        }
        value
    }
}

fn bool_to_f32(value: bool) -> f32 {
    if value { 1.0 } else { 0.0 }
}

fn pair_value(negative: KeyCode, positive: KeyCode, input: &InputState) -> f32 {
    pair_value_impl(input.is_down(negative), input.is_down(positive))
}

fn pair_value_impl(negative: bool, positive: bool) -> f32 {
    let mut value = 0.0;
    if negative {
        value -= 1.0;
    }
    if positive {
        value += 1.0;
    }
    value
}

fn apply_modifiers(modifiers: &[Modifier], mut value: f32) -> f32 {
    for modifier in modifiers {
        match modifier {
            Modifier::Deadzone(threshold) => {
                if value.abs() < *threshold {
                    value = 0.0;
                }
            }
            Modifier::Negate => value = -value,
            Modifier::Scale(factor) => value *= *factor,
            Modifier::Tap | Modifier::Hold(_) => {}
        }
    }
    value
}

fn zero_value(kind: ActionKind) -> ActionValue {
    match kind {
        ActionKind::Digital => ActionValue::Bool(false),
        ActionKind::Axis => ActionValue::Axis(0.0),
        ActionKind::Axis2D => ActionValue::Axis2D(mir_math::Vec2::ZERO),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context_with_movement() -> InputMappingContext {
        let mut context = InputMappingContext::new();
        context.add_action(
            InputAction::new("move", ActionKind::Axis2D)
                .with_binding(Binding::KeyPair {
                    negative: KeyCode::A,
                    positive: KeyCode::D,
                })
                .with_binding(Binding::KeyPair {
                    negative: KeyCode::S,
                    positive: KeyCode::W,
                }),
        );
        context
    }

    #[test]
    fn digital_action_reads_held_key_and_tap() {
        let mut context = InputMappingContext::new();
        context.add_action(
            InputAction::new("jump", ActionKind::Digital)
                .with_binding(Binding::Key(KeyCode::Space)),
        );
        let mut input = InputState::default();
        assert!(!context.is_active("jump", &input));

        input.press(KeyCode::Space);
        assert!(context.is_active("jump", &input));

        // Tap 修饰器只认按下沿。
        let mut tap_context = InputMappingContext::new();
        tap_context.add_action(
            InputAction::new("jump", ActionKind::Digital)
                .with_binding(Binding::Key(KeyCode::Space))
                .with_modifier(Modifier::Tap),
        );
        assert!(tap_context.is_active("jump", &input));
        input.end_frame();
        assert!(!tap_context.is_active("jump", &input));
    }

    #[test]
    fn hold_modifier_requires_tick_and_threshold() {
        let mut context = InputMappingContext::new();
        context.add_action(
            InputAction::new("charge", ActionKind::Digital)
                .with_binding(Binding::Key(KeyCode::F))
                .with_modifier(Modifier::Hold(0.5)),
        );
        let mut input = InputState::default();
        input.press(KeyCode::F);
        context.tick(&input, 0.2);
        assert!(!context.is_active("charge", &input));
        context.tick(&input, 0.3);
        assert!(context.is_active("charge", &input));

        input.release(KeyCode::F);
        context.tick(&input, 0.1);
        assert!(!context.is_active("charge", &input));
    }

    #[test]
    fn axis_action_applies_modifiers() {
        let mut context = InputMappingContext::new();
        context.add_action(
            InputAction::new("look_x", ActionKind::Axis)
                .with_binding(Binding::MouseDelta(Vec2Axis::X))
                .with_modifier(Modifier::Scale(0.5))
                .with_modifier(Modifier::Deadzone(0.25)),
        );
        let mut input = InputState::default();
        input.set_mouse_delta(0.2, 0.0);
        assert_eq!(context.axis("look_x", &input), 0.0, "死区内归零");
        input.end_frame();
        input.set_mouse_delta(1.0, 0.0);
        assert!((context.axis("look_x", &input) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn axis2d_action_reads_key_pairs() {
        let context = context_with_movement();
        let mut input = InputState::default();
        input.press(KeyCode::W);
        input.press(KeyCode::D);
        let value = context.axis2d("move", &input);
        assert_eq!(value.x, 1.0);
        assert_eq!(value.y, 1.0);
    }

    #[test]
    fn disabled_context_does_not_passthrough() {
        let mut context = context_with_movement();
        let mut input = InputState::default();
        input.press(KeyCode::W);
        assert_eq!(context.axis2d("move", &input).y, 1.0);
        context.set_enabled(false);
        assert_eq!(context.axis2d("move", &input), mir_math::Vec2::ZERO);
        assert!(!context.is_enabled());
    }

    #[test]
    fn rebind_and_toml_roundtrip() {
        let mut context = context_with_movement();
        context
            .rebind(
                "move",
                0,
                Binding::KeyPair {
                    negative: KeyCode::ArrowLeft,
                    positive: KeyCode::ArrowRight,
                },
            )
            .unwrap();
        let config = context.to_config();
        let text = config.to_toml().unwrap();
        let parsed = InputBindingsConfig::from_toml(&text).unwrap();
        assert_eq!(parsed.actions.len(), 1);

        let mut restored = InputMappingContext::new();
        restored.add_action(InputAction::new("move", ActionKind::Axis2D).with_binding(
            Binding::KeyPair {
                negative: KeyCode::A,
                positive: KeyCode::D,
            },
        ));
        restored.load_config(&parsed);
        let mut input = InputState::default();
        input.press(KeyCode::ArrowRight);
        assert_eq!(restored.axis2d("move", &input).x, 1.0);
    }

    #[test]
    fn unknown_action_and_bad_slot_are_errors() {
        let mut context = InputMappingContext::new();
        assert!(matches!(
            context.rebind("missing", 0, Binding::Key(KeyCode::A)),
            Err(InputError::UnknownAction(_))
        ));
        context.add_action(InputAction::new("jump", ActionKind::Digital));
        assert!(matches!(
            context.rebind("jump", 0, Binding::Key(KeyCode::A)),
            Err(InputError::RebindOutOfRange { .. })
        ));
    }

    #[test]
    fn chord_requires_modifier() {
        let mut context = InputMappingContext::new();
        context.add_action(
            InputAction::new("sprint", ActionKind::Digital).with_binding(Binding::Chord {
                modifier: KeyCode::ShiftLeft,
                key: KeyCode::W,
            }),
        );
        let mut input = InputState::default();
        input.press(KeyCode::W);
        assert!(!context.is_active("sprint", &input));
        input.press(KeyCode::ShiftLeft);
        assert!(context.is_active("sprint", &input));
    }
}
