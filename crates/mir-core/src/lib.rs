//! 引擎核心：主循环与生命周期。

#![forbid(unsafe_code)]

pub mod time;

use std::time::Instant;

use mir_window::{ButtonState, WindowApp, WindowEvent};
use time::{FrameStats, Time};

/// 引擎配置。
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// 窗口标题
    pub title: String,
    /// 窗口尺寸
    pub width: u32,
    pub height: u32,
    /// 目标帧率（0 表示不限制）
    pub target_fps: u32,
    /// 最大运行帧数（`None` 表示不限；用于 headless 测试与演示自动退出）
    pub max_frames: Option<u64>,
    /// Vulkan 校验层开关；debug 默认开启，单元测试默认关闭以避免噪音。
    pub validation: bool,
    /// 渲染后端偏好：默认先 wgpu，失败自动回退手写 Vulkan 后端。
    pub backend: mir_render::BackendPreference,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            title: "Miriya".to_string(),
            width: 1280,
            height: 720,
            target_fps: 60,
            max_frames: None,
            validation: cfg!(debug_assertions) && !cfg!(test),
            backend: mir_render::BackendPreference::default(),
        }
    }
}

/// 应用状态 trait，由 app 层实现，引擎在主循环中回调。
pub trait AppState {
    /// 引擎启动时调用一次。
    ///
    /// 窗口模式下在窗口/渲染器初始化尝试之后调用（失败时随后请求退出）；
    /// headless 模式下在 `renderer.init()` 之后调用。因此实现可安全创建 GPU 资源。
    fn on_start(&mut self, _ctx: &mut EngineContext) {}
    /// 每帧逻辑更新。
    fn on_update(&mut self, _ctx: &mut EngineContext, _dt: f32) {}
    /// 每帧渲染（逻辑更新之后）。
    fn on_render(&mut self, _ctx: &mut EngineContext) {}
    /// 引擎退出前调用一次。
    fn on_exit(&mut self, _ctx: &mut EngineContext) {}
}

/// 传给应用层的引擎上下文，聚合各子系统。
pub struct EngineContext {
    pub time: Time,
    pub input: mir_input::InputState,
    /// 语义动作映射（M7）。应用可在 `on_start` 注册动作；主循环每帧推进其计时。
    pub mapping: mir_input::InputMappingContext,
    /// ECS 世界与分阶段系统调度（M7）。`AppState` 回调仍可用，调度在其之前执行。
    pub world: mir_ecs::World,
    pub schedule: mir_ecs::Schedule,
    pub renderer: mir_render::RenderContext,
    pub assets: mir_asset::AssetServer,
    pub stats: FrameStats,
    /// 物理固定步胶水；默认使用 `NullPhysicsBackend` 且未创建世界（M6 批次 A）。
    pub physics: mir_physics::PhysicsRuntime,
    /// 待应用到窗口的光标捕获请求；由主循环消费（headless 下不会被消费）。
    cursor_capture_request: Option<bool>,
}

impl EngineContext {
    /// 请求退出引擎主循环。
    pub fn request_exit(&mut self) {
        self.renderer.exit_requested = true;
    }

    /// 请求锁定/释放鼠标光标；主循环在下一帧应用到窗口。
    ///
    /// 无窗口（headless）运行时该请求不会被消费，也不产生副作用。
    pub fn set_cursor_captured(&mut self, captured: bool) {
        self.cursor_capture_request = Some(captured);
    }

    /// 平台层：把窗口事件翻译成输入状态与退出请求。
    pub fn on_window_event(&mut self, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.request_exit(),
            WindowEvent::Resized { width, height } => self.renderer.resize(width, height),
            WindowEvent::Keyboard { key, state } => match state {
                ButtonState::Pressed => self.input.press(key),
                ButtonState::Released => self.input.release(key),
            },
            WindowEvent::CursorMoved { x, y } => {
                self.input.set_mouse_pos(mir_math::Vec2::new(x, y));
            }
            WindowEvent::MouseMotion { dx, dy } => self.input.set_mouse_delta(dx, dy),
            WindowEvent::MouseButton { button, state } => match state {
                ButtonState::Pressed => self.input.press_mouse(button),
                ButtonState::Released => self.input.release_mouse(button),
            },
            WindowEvent::Focused(false) => self.input.clear(),
            WindowEvent::Focused(true) => {}
        }
    }
}

fn frame_target(config: &EngineConfig) -> Option<f64> {
    if config.target_fps > 0 {
        Some(1.0 / config.target_fps as f64)
    } else {
        None
    }
}

fn make_context(config: &EngineConfig) -> EngineContext {
    EngineContext {
        time: Time::new(),
        input: mir_input::InputState::default(),
        mapping: mir_input::InputMappingContext::new(),
        world: {
            let mut world = mir_ecs::World::new();
            world.insert_resource(mir_ecs::ExitRequested(false));
            world
        },
        schedule: mir_ecs::Schedule::new(),
        renderer: mir_render::RenderContext::new(config.width, config.height)
            .with_validation(config.validation)
            .with_backend(config.backend),
        assets: mir_asset::AssetServer::new(),
        stats: FrameStats::default(),
        physics: mir_physics::PhysicsRuntime::with_null_backend(mir_physics::FixedStep::from_hz(
            60.0,
        )),
        cursor_capture_request: None,
    }
}

/// 驱动一帧：时间推进 → 逻辑 → 渲染 → 帧统计 → 清理输入沿 → 帧率限制。
fn tick(
    ctx: &mut EngineContext,
    app: &mut dyn AppState,
    frame_start: Instant,
    target: Option<f64>,
) {
    // 资产完成队列只在主线程结算；IO/解码已由 rayon 作业池完成（ADR-0013）。
    ctx.assets.poll();
    ctx.time.update();
    let dt = ctx.time.delta_secs();
    if let Err(error) = ctx.physics.advance(dt) {
        mir_log::error!("物理固定步推进失败：{error}");
    }

    // 把渲染/窗口侧的退出请求同步进 ECS 资源，供系统读取；
    // 再驱动分阶段系统调度（M7），系统也可通过 ExitRequested 反写退出。
    if ctx.renderer.exit_requested
        && let Some(exit) = ctx.world.get_resource_mut::<mir_ecs::ExitRequested>()
    {
        exit.0 = true;
    }
    if let Err(error) = ctx
        .schedule
        .run(&mut ctx.world, std::time::Duration::from_secs_f32(dt))
    {
        mir_log::error!("系统调度失败：{error}");
    }
    if ctx
        .world
        .get_resource::<mir_ecs::ExitRequested>()
        .is_some_and(|exit| exit.0)
    {
        ctx.request_exit();
    }

    // 推进动作映射计时（长按等），使 app.on_update 读到当帧的动作状态。
    ctx.mapping.tick(&ctx.input, dt);
    app.on_update(ctx, dt);
    app.on_render(ctx);
    ctx.stats.update(dt);
    ctx.input.end_frame();

    if let Some(target) = target {
        let elapsed = frame_start.elapsed().as_secs_f64();
        if elapsed < target {
            std::thread::sleep(std::time::Duration::from_secs_f64(target - elapsed));
        }
    }
}

/// 把引擎主循环适配为窗口事件循环的回调。
struct FrameDriver<'a> {
    config: EngineConfig,
    ctx: EngineContext,
    app: &'a mut dyn AppState,
    started: bool,
}

impl FrameDriver<'_> {
    /// 保证 `AppState::on_start` 在生命周期内只调用一次。
    fn ensure_started(&mut self) {
        if !self.started {
            self.started = true;
            self.app.on_start(&mut self.ctx);
        }
    }

    /// 渲染初始化结果落地后的统一生命周期推进：先调用 `on_start`，
    /// 若初始化失败再请求退出，保证 `on_start -> on_exit` 成对。
    fn finish_renderer_init(&mut self, result: Result<(), mir_render::RenderInitError>) {
        let failed = result.is_err();
        if let Err(error) = result {
            eprintln!("渲染初始化失败：{error}");
        }
        self.ensure_started();
        if failed {
            self.ctx.request_exit();
        }
    }
}

impl WindowApp for FrameDriver<'_> {
    fn on_window_created(&mut self, window: &mir_window::Window) {
        let result = self.ctx.renderer.init_with_window(window, window);
        self.finish_renderer_init(result);
    }

    fn on_event(&mut self, event: WindowEvent) {
        self.ctx.on_window_event(event);
    }

    fn on_window_destroyed(&mut self) {
        self.ctx.renderer.release_window_surface();
    }

    fn on_frame(&mut self, window: &mir_window::Window) {
        let target = frame_target(&self.config);
        tick(&mut self.ctx, self.app, Instant::now(), target);

        // 应用本帧新产生的光标捕获请求（在 update 之后，使状态当帧生效）。
        if let Some(captured) = self.ctx.cursor_capture_request.take()
            && !window.set_cursor_captured(captured)
        {
            eprintln!("光标捕获失败：请求 {captured}");
        }

        if self
            .config
            .max_frames
            .is_some_and(|max| self.ctx.stats.frames >= max)
        {
            self.ctx.request_exit();
        }
    }

    fn should_exit(&self) -> bool {
        self.ctx.renderer.exit_requested
    }
}

/// 引擎本体，负责驱动主循环。
pub struct Engine {
    config: EngineConfig,
}

impl Engine {
    pub fn new(config: EngineConfig) -> Self {
        // 进程内只安装一次；之后渲染校验层与引擎日志都通过同一后端输出。
        mir_log::init(mir_log::Level::Info);
        Self { config }
    }

    /// 打开窗口并运行主循环，直到应用请求退出或窗口关闭。
    ///
    /// 生命周期顺序：窗口创建 → 渲染器初始化（失败也继续）→ `on_start` 一次 →
    /// 逐帧回调 → 窗口销毁前释放 surface → `on_exit`。
    pub fn run(&self, app: &mut dyn AppState) {
        let mut driver = FrameDriver {
            config: self.config.clone(),
            ctx: make_context(&self.config),
            app,
            started: false,
        };

        let window_config = mir_window::WindowConfig {
            title: self.config.title.clone(),
            width: self.config.width,
            height: self.config.height,
        };
        mir_window::run(window_config, &mut driver);

        // 极端情况下事件循环未创建窗口便返回：补调 on_start，保持与 on_exit 成对。
        driver.ensure_started();
        driver.app.on_exit(&mut driver.ctx);
        driver.ctx.assets.shutdown();
    }

    /// 无窗口运行指定帧数（headless 测试用）；不创建事件循环。
    ///
    /// 在 `renderer.init()` 之后调用一次 `on_start`，结束时调用 `on_exit`。
    pub fn run_headless(&self, app: &mut dyn AppState, frames: u64) {
        let mut ctx = make_context(&self.config);
        ctx.renderer.init();
        app.on_start(&mut ctx);

        let target = frame_target(&self.config);
        for _ in 0..frames {
            tick(&mut ctx, app, Instant::now(), target);
            if ctx.renderer.exit_requested {
                break;
            }
        }

        app.on_exit(&mut ctx);
        ctx.assets.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CountingApp {
        updates: u64,
        renders: u64,
        started: bool,
        exited: bool,
    }

    impl AppState for CountingApp {
        fn on_start(&mut self, _ctx: &mut EngineContext) {
            self.started = true;
        }
        fn on_update(&mut self, _ctx: &mut EngineContext, _dt: f32) {
            self.updates += 1;
        }
        fn on_render(&mut self, _ctx: &mut EngineContext) {
            self.renders += 1;
        }
        fn on_exit(&mut self, _ctx: &mut EngineContext) {
            self.exited = true;
        }
    }

    #[test]
    fn validation_default_follows_build_profile() {
        assert_eq!(
            EngineConfig::default().validation,
            cfg!(debug_assertions) && !cfg!(test)
        );
    }

    #[test]
    fn headless_1000_frames() {
        let engine = Engine::new(EngineConfig {
            title: "headless".to_string(),
            target_fps: 0,
            ..Default::default()
        });
        let mut app = CountingApp {
            updates: 0,
            renders: 0,
            started: false,
            exited: false,
        };
        engine.run_headless(&mut app, 1000);
        assert!(app.started);
        assert!(app.exited);
        assert_eq!(app.updates, 1000);
        assert_eq!(app.renders, 1000);
    }

    #[test]
    fn frame_driver_calls_on_start_once_and_requests_exit_on_init_failure() {
        struct StartCounter(usize);
        impl AppState for StartCounter {
            fn on_start(&mut self, _ctx: &mut EngineContext) {
                self.0 += 1;
            }
        }

        let config = EngineConfig::default();
        let mut app = StartCounter(0);
        let ctx = make_context(&config);
        let mut driver = FrameDriver {
            config,
            ctx,
            app: &mut app,
            started: false,
        };
        driver.finish_renderer_init(Err(mir_render::RenderInitError::Wgpu(
            "injected".to_string(),
        )));
        assert!(driver.started);
        assert!(driver.ctx.renderer.exit_requested);
        // 第二次调用不应重复触发 on_start。
        driver.ensure_started();
        drop(driver);
        assert_eq!(app.0, 1);
    }

    #[test]
    fn window_events_update_input_and_exit() {
        let mut ctx = make_context(&EngineConfig::default());
        assert!(!ctx.physics.world_created());
        assert_eq!(
            ctx.physics.fixed_step(),
            mir_physics::FixedStep::from_hz(60.0)
        );
        ctx.on_window_event(WindowEvent::Keyboard {
            key: mir_input::KeyCode::W,
            state: ButtonState::Pressed,
        });
        assert!(ctx.input.is_down(mir_input::KeyCode::W));
        assert!(ctx.input.just_pressed(mir_input::KeyCode::W));

        ctx.on_window_event(WindowEvent::MouseMotion { dx: 4.0, dy: -3.0 });
        assert_eq!(ctx.input.mouse_delta(), mir_math::Vec2::new(4.0, -3.0));

        ctx.on_window_event(WindowEvent::Resized {
            width: 800,
            height: 600,
        });
        assert_eq!(ctx.renderer.size(), (800, 600));

        ctx.on_window_event(WindowEvent::CloseRequested);
        assert!(ctx.renderer.exit_requested);
    }

    #[test]
    fn cursor_capture_request_is_recorded_once() {
        let mut ctx = make_context(&EngineConfig::default());
        assert_eq!(ctx.cursor_capture_request, None);

        ctx.set_cursor_captured(true);
        assert_eq!(ctx.cursor_capture_request, Some(true));

        ctx.set_cursor_captured(false);
        assert_eq!(ctx.cursor_capture_request, Some(false));

        // 主循环消费后回到 None（headless 下不会被消费，仍保留请求）。
        assert_eq!(ctx.cursor_capture_request.take(), Some(false));
        assert_eq!(ctx.cursor_capture_request, None);
    }

    #[test]
    fn schedule_drives_systems_and_exit_request_propagates() {
        let engine = Engine::new(EngineConfig {
            title: "schedule".to_string(),
            target_fps: 0,
            ..Default::default()
        });
        // 上下文构造与调度注册分两步：单独构造 ctx 以注册系统。
        let mut ctx = make_context(&engine.config);
        let counter = std::rc::Rc::new(std::cell::Cell::new(0u32));
        {
            let counter = std::rc::Rc::clone(&counter);
            ctx.schedule.add_system(
                mir_ecs::SystemStage::Update,
                move |_world: &mut mir_ecs::World, _dt: f32| {
                    counter.set(counter.get() + 1);
                    Ok(())
                },
            );
        }
        let mut app = CountingApp {
            updates: 0,
            renders: 0,
            started: false,
            exited: false,
        };
        let target = frame_target(&engine.config);
        for _ in 0..3 {
            tick(&mut ctx, &mut app, Instant::now(), target);
        }
        assert_eq!(counter.get(), 3, "Update 系统每帧执行一次");

        // 系统通过 ExitRequested 资源反写退出，主循环应传递到渲染层标志。
        ctx.world
            .get_resource_mut::<mir_ecs::ExitRequested>()
            .unwrap()
            .0 = true;
        tick(&mut ctx, &mut app, Instant::now(), target);
        assert!(ctx.renderer.exit_requested);
    }
}
