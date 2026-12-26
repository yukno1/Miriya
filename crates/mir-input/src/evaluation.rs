//! 语义动作求值：按绑定与修饰器把 [`InputState`] 转成 [`ActionValue`]。

use std::collections::HashMap;

use crate::action::{ActionKind, ActionValue, Binding, InputAction, Modifier, Vec2Axis};
use crate::{InputState, KeyCode};

pub(crate) fn evaluate(
    action: &InputAction,
    input: &InputState,
    hold_timers: &HashMap<String, f32>,
) -> ActionValue {
    match action.kind() {
        ActionKind::Digital => ActionValue::Bool(eval_digital(action, input, hold_timers)),
        ActionKind::Axis => ActionValue::Axis(eval_axis(action, input)),
        ActionKind::Axis2D => ActionValue::Axis2D(eval_axis2d(action, input)),
    }
}

fn eval_digital(
    action: &InputAction,
    input: &InputState,
    hold_timers: &HashMap<String, f32>,
) -> bool {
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
            && hold_timers
                .get(action.name())
                .is_some_and(|elapsed| *elapsed >= threshold);
    }

    active
}

fn eval_axis(action: &InputAction, input: &InputState) -> f32 {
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

fn eval_axis2d(action: &InputAction, input: &InputState) -> mir_math::Vec2 {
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

pub(crate) fn zero_value(kind: ActionKind) -> ActionValue {
    match kind {
        ActionKind::Digital => ActionValue::Bool(false),
        ActionKind::Axis => ActionValue::Axis(0.0),
        ActionKind::Axis2D => ActionValue::Axis2D(mir_math::Vec2::ZERO),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_value_cancels_opposite_keys() {
        assert_eq!(pair_value_impl(true, true), 0.0);
        assert_eq!(pair_value_impl(false, true), 1.0);
        assert_eq!(pair_value_impl(true, false), -1.0);
    }
}
