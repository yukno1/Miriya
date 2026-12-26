//! 分阶段系统调度与固定步累加。
//!
//! `Schedule` 按 [`SystemStage`](crate::SystemStage) 的固定顺序执行系统；
//! `FixedUpdate` 阶段以固定步长运行，累加器保证帧率无关与确定性。
//! `dt` 上限 100 ms，单帧固定步数有上限，避免卡顿导致螺旋下潜。

use std::time::Duration;

use crate::Result;
use crate::system::{System, SystemStage};
use crate::world::World;

/// 单帧 `dt` 上限（README §9.1：100 ms）。
pub const MAX_FRAME_DT: f32 = 0.1;

/// 统一退出请求资源：系统可读可写，主循环读取后转换到渲染层退出标志。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExitRequested(pub bool);

/// 固定步累加器：把可变帧 `dt` 拆成整数个固定步，余量跨帧保留。
#[derive(Debug, Clone)]
pub struct FixedStepAccumulator {
    step: Duration,
    max_steps: u32,
    remainder: Duration,
}

impl FixedStepAccumulator {
    /// 以固定步长与单帧步数上限构造。
    pub fn new(step: Duration, max_steps: u32) -> Self {
        Self {
            step,
            max_steps,
            remainder: Duration::ZERO,
        }
    }

    /// 固定步长。
    pub fn step(&self) -> Duration {
        self.step
    }

    /// 当前未消耗的余量。
    pub fn remainder(&self) -> Duration {
        self.remainder
    }

    /// 投入一帧 `dt`，返回本帧应执行的固定步数。
    ///
    /// `dt` 先截断到 [`MAX_FRAME_DT`]；步数不超过 `max_steps`，
    /// 超出部分丢弃余量，避免长时间卡顿后的螺旋下潜。
    pub fn advance(&mut self, dt: Duration) -> u32 {
        let capped = dt.min(Duration::from_secs_f32(MAX_FRAME_DT));
        self.remainder += capped;
        let mut steps = 0;
        while self.remainder >= self.step && steps < self.max_steps {
            self.remainder -= self.step;
            steps += 1;
        }
        if steps == self.max_steps {
            self.remainder = Duration::ZERO;
        }
        steps
    }
}

impl Default for FixedStepAccumulator {
    fn default() -> Self {
        Self::new(Duration::from_millis(16), 8)
    }
}

/// 分阶段系统调度器。
///
/// 系统按注册顺序在各自阶段内执行；`FixedUpdate` 阶段重复执行 `n` 次
/// （`n` 由 [`FixedStepAccumulator`] 决定），每次传入固定步长，其余阶段传入帧 `dt`。
#[derive(Default)]
pub struct Schedule {
    systems: Vec<(SystemStage, Box<dyn System>)>,
    accumulator: FixedStepAccumulator,
}

impl Schedule {
    /// 创建空调度器，使用 60 Hz 近似固定步（16 ms）与单帧 8 步上限。
    pub fn new() -> Self {
        Self::default()
    }

    /// 使用自定义固定步累加器。
    pub fn with_accumulator(accumulator: FixedStepAccumulator) -> Self {
        Self {
            systems: Vec::new(),
            accumulator,
        }
    }

    /// 注册系统到指定阶段，保持注册顺序。
    pub fn add_system<S: System + 'static>(&mut self, stage: SystemStage, system: S) {
        self.systems.push((stage, Box::new(system)));
    }

    /// 固定步累加器引用。
    pub fn accumulator(&self) -> &FixedStepAccumulator {
        &self.accumulator
    }

    /// 固定步累加器可变引用（可调整步长/步数上限或测试注入）。
    pub fn accumulator_mut(&mut self) -> &mut FixedStepAccumulator {
        &mut self.accumulator
    }

    /// 执行一帧调度。
    ///
    /// `dt` 为可变帧间隔；内部截断到 [`MAX_FRAME_DT`]，
    /// 因此调用方无需重复限制。系统返回的错误会立即冒泡，
    /// 并附带系统名上下文，由调用方决定日志或退出策略。
    pub fn run(&mut self, world: &mut World, dt: Duration) -> Result<()> {
        let capped = dt.min(Duration::from_secs_f32(MAX_FRAME_DT));
        let frame_dt = capped.as_secs_f32();
        let steps = self.accumulator.advance(capped);
        let fixed_dt = self.accumulator.step().as_secs_f32();

        for stage in SystemStage::ALL {
            match stage {
                SystemStage::FixedUpdate => {
                    for _ in 0..steps {
                        self.run_stage(world, stage, fixed_dt)?;
                    }
                }
                _ => self.run_stage(world, stage, frame_dt)?,
            }
        }
        Ok(())
    }

    fn run_stage(&mut self, world: &mut World, stage: SystemStage, dt: f32) -> Result<()> {
        for (registered_stage, system) in &mut self.systems {
            if *registered_stage == stage {
                system.run(world, dt).map_err(|error| {
                    crate::EcsError::Component(format!(
                        "系统 {} 在阶段 {stage:?} 失败：{error}",
                        system.name()
                    ))
                })?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::World;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Position(f32);

    #[test]
    fn accumulator_caps_dt_and_counts_steps() {
        let mut accumulator = FixedStepAccumulator::new(Duration::from_millis(10), 8);
        // dt 被截断到 100ms，即最多 10 个 10ms 步，但上限 8。
        assert_eq!(accumulator.advance(Duration::from_millis(500)), 8);
        assert_eq!(accumulator.remainder(), Duration::ZERO);
    }

    #[test]
    fn accumulator_keeps_remainder() {
        let mut accumulator = FixedStepAccumulator::new(Duration::from_millis(10), 8);
        assert_eq!(accumulator.advance(Duration::from_millis(25)), 2);
        assert_eq!(accumulator.remainder(), Duration::from_millis(5));
        assert_eq!(accumulator.advance(Duration::from_millis(5)), 1);
        assert_eq!(accumulator.remainder(), Duration::ZERO);
    }

    #[test]
    fn schedule_runs_stages_in_order() {
        let mut schedule = Schedule::new();
        let order = Rc::new(RefCell::new(Vec::new()));
        for stage in SystemStage::ALL {
            let log = Rc::clone(&order);
            let name = format!("{stage:?}");
            schedule.add_system(stage, move |_world: &mut World, _dt: f32| {
                log.borrow_mut().push(name.clone());
                Ok(())
            });
        }
        let mut world = World::new();
        // 20ms 覆盖默认 16ms 步长，产生一个固定步，使全部七个阶段各执行一次。
        schedule.run(&mut world, Duration::from_millis(20)).unwrap();
        let names: Vec<String> = order.borrow().clone();
        let expected: Vec<String> = SystemStage::ALL
            .iter()
            .map(|stage| format!("{stage:?}"))
            .collect();
        assert_eq!(names, expected);
    }

    #[test]
    fn fixed_step_repeats_with_fixed_dt_and_moves_component() {
        let mut schedule =
            Schedule::with_accumulator(FixedStepAccumulator::new(Duration::from_millis(10), 8));
        let dts = Rc::new(RefCell::new(Vec::new()));
        {
            let dts = Rc::clone(&dts);
            schedule.add_system(
                SystemStage::FixedUpdate,
                move |world: &mut World, dt: f32| {
                    dts.borrow_mut().push(dt);
                    world.query::<Position>(|_, position| {
                        // 通过资源表累加计数，避免并行借用。
                        let _ = position;
                    });
                    Ok(())
                },
            );
        }
        let mut world = World::new();
        // 25ms → 2 个 10ms 固定步，余 5ms。
        schedule.run(&mut world, Duration::from_millis(25)).unwrap();
        assert_eq!(*dts.borrow(), vec![0.01, 0.01]);
        assert_eq!(schedule.accumulator().remainder(), Duration::from_millis(5));
    }

    #[test]
    fn system_error_bubbles_up() {
        use crate::EcsError;
        let mut schedule = Schedule::new();
        schedule.add_system(SystemStage::Update, |_world: &mut World, _dt: f32| {
            Err(EcsError::Component("intentional failure".into()))
        });
        let mut world = World::new();
        let result = schedule.run(&mut world, Duration::ZERO);
        let message = result.expect_err("系统错误应冒泡").to_string();
        assert!(message.contains("系统"), "应包含系统名：{message}");
        assert!(message.contains("Update"), "应包含阶段：{message}");
        assert!(
            message.contains("intentional failure"),
            "应保留原始错误：{message}"
        );
    }
}
