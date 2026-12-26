//! Miriya 示例应用：展示如何基于 engine crate 搭建游戏。

#![forbid(unsafe_code)]

use miriya_engine::asset::{
    AssetState, AudioAsset, Handle, HdrAsset, ImageAsset, MaterialAsset, MeshAsset,
};
use miriya_engine::core::{AppState, EngineConfig, EngineContext};
use miriya_engine::input::{
    BOOST_ACTION, KeyCode, LOOK_ACTION, MOVE_ACTION, MouseButton, VERTICAL_ACTION,
};
use miriya_engine::math::interop::{
    meters_to_centimeters as m_to_cm, meters_to_centimeters_vec3 as mvec_to_cm,
};
use miriya_engine::math::{Aabb, Frustum, Quat, Transform, Vec2, Vec3};
use miriya_engine::render::{
    BackendPreference, CameraFrame, ImageFormat, InstanceData, LightData, LightKind, MaterialData,
    MaterialHandle, MeshHandle, MipRange, ShadowCascadeData, ShadowData, TextureData,
    TextureHandle,
};
use miriya_engine::scene::{
    ActorId, Camera, CameraController, CameraInput, Level, WorldTransforms,
};

mod debug_shapes;
mod fps_demo;

/// 演示物体使用的程序化几何（R-12）。
#[derive(Debug, Clone, Copy)]
enum Prop {
    Cube,
    Sphere,
    Torus,
}

/// 游戏状态：实现引擎的 `AppState` trait。
struct Game {
    level: Level,
    /// 演示物体：Actor + 几何类型 + 材质下标（`self.materials` 的下标）。
    props: Vec<(ActorId, Prop, usize)>,
    /// 阵列中心的 Actor（自转圆环），用于逐帧更新。
    center: ActorId,
    /// M4 资产路径：cook 后的示例音频；缺失时保留程序化几何回退。
    audio_handle: Option<Handle<AudioAsset>>,
    asset_ready_reported: bool,
    /// M5 批次 E：cook 后的 equirect HDR 环境贴图；缺失时保留半球环境项。
    hdr_handle: Option<Handle<HdrAsset>>,
    environment_applied: bool,
    /// M5 批次 G：一个 GLB cook 出的 mesh/material/albedo 三份资产。
    glb_mesh_asset: Option<Handle<MeshAsset>>,
    glb_material_asset: Option<Handle<MaterialAsset>>,
    glb_albedo_asset: Option<Handle<ImageAsset>>,
    /// GLB 资产就绪后提升的 GPU 资源与场景 Actor。
    glb_mesh: Option<MeshHandle>,
    glb_material: Option<MaterialHandle>,
    glb_actor: Option<ActorId>,
    glb_aabb: Option<Aabb>,
    glb_ready: bool,
    glb_failed: bool,
    /// 网格句柄（渲染初始化后才能创建，故惰性创建）。
    meshes: Option<(MeshHandle, MeshHandle, MeshHandle)>,
    mesh_failed: bool,
    /// M6 批次 C：物理调试形状使用的常驻低模网格，与演示网格分离。
    debug_cube: Option<MeshHandle>,
    debug_sphere: Option<MeshHandle>,
    debug_meshes_failed: bool,
    /// 材质句柄（R-12：metallic/roughness 梯度 + 金圆环 + 自发光球），惰性创建。
    materials: Vec<MaterialHandle>,
    materials_failed: bool,
    /// 演示棋盘贴图（M5 批次 B 可见验证）：渲染初始化后惰性上传。
    demo_texture: Option<TextureHandle>,
    demo_texture_failed: bool,
    /// 自由飞行相机与控制器（输入无关，便于 headless 验证）。
    camera: Camera,
    camera_controller: CameraController,
    looking: bool,
    /// `--stats`：收集 GPU pass 耗时并定期输出。
    stats_enabled: bool,
    /// `--graph-dump`：每帧 dump RenderGraph 依赖图。
    graph_dump: bool,
    /// `--stats` 时累计各 pass 的 GPU 耗时（毫秒），退出时输出平均值。
    pass_time_total: Vec<(String, f64)>,
    /// 参与 GPU 耗时统计的帧数。
    pass_time_frames: u32,
    /// 上一帧剔除后实际提交的实例数（R-13 剔除生效的可观测诊断）。
    last_submitted: usize,
    /// M7：FPS 闭环演示（移动/射击/死亡/重开的 Rust 侧骨架）。
    fps: fps_demo::FpsDemo,
    /// HUD 文本节流：距离上次打印经过的秒数。
    hud_print_timer: f32,
}

impl Game {
    fn new(stats_enabled: bool, graph_dump: bool, headless: bool) -> Self {
        let mut level = Level::new("demo");
        let mut props: Vec<(ActorId, Prop, usize)> = Vec::new();
        // 根 Actor 保持恒等变换：立方体挂到其下验证层级链路，但不改变 v0.2 画面。
        let root = level.spawn_actor("root").expect("创建根 Actor 失败");

        // 3×3 阵列（去掉中心位置留给自转圆环）：列向金属度梯度、行向粗糙度梯度。
        // M3 起所有世界位置/尺寸以厘米表示；下列字面量仍按米设计，统一经 interop 转换。
        for (row, x) in [-3.0_f32, 0.0, 3.0].into_iter().enumerate() {
            for (column, y) in [-3.0_f32, 0.0, 3.0].into_iter().enumerate() {
                if row == 1 && column == 1 {
                    continue; // 中心留给圆环
                }
                let actor = level
                    .spawn_actor_with_transform(
                        format!("cube-{row}-{column}"),
                        Transform {
                            // 抬高 1 m 让立方体与地面分离，CSM 投影在默认机位可见。
                            position: mvec_to_cm(Vec3::new(x, y, 1.0)),
                            // 单位网格以厘米解释，缩放倍率按目标尺寸一次性校准。
                            scale: Vec3::splat(m_to_cm(2.0)),
                            ..Default::default()
                        },
                    )
                    .expect("创建立方体 Actor 失败");
                level
                    .set_parent(actor, root)
                    .expect("设置立方体父子关系失败");
                props.push((actor, Prop::Cube, props.len()));
            }
        }

        // 阵列中心：自转金属圆环。
        let center = level
            .spawn_actor_with_transform(
                "center-torus",
                Transform {
                    position: mvec_to_cm(Vec3::new(0.0, 0.0, 2.0)),
                    scale: Vec3::splat(m_to_cm(1.0)),
                    ..Default::default()
                },
            )
            .expect("创建圆环 Actor 失败");
        props.push((center, Prop::Torus, props.len()));

        // 两枚球：粗糙红塑料（左后）与自发光（右前），验证 emissive 与漫反射对照。
        let plastic_sphere = level
            .spawn_actor_with_transform(
                "plastic-sphere",
                Transform {
                    position: mvec_to_cm(Vec3::new(-8.0, 0.0, 2.0)),
                    scale: Vec3::splat(m_to_cm(1.5)),
                    ..Default::default()
                },
            )
            .expect("创建塑料球 Actor 失败");
        props.push((plastic_sphere, Prop::Sphere, props.len()));

        let emissive_sphere = level
            .spawn_actor_with_transform(
                "emissive-sphere",
                Transform {
                    position: mvec_to_cm(Vec3::new(0.0, 8.0, 2.0)),
                    scale: Vec3::splat(m_to_cm(1.2)),
                    ..Default::default()
                },
            )
            .expect("创建自发光球 Actor 失败");
        props.push((emissive_sphere, Prop::Sphere, props.len()));

        // M5 批次 F：复用单位立方体作为 30×30 m 地面，顶面与立方体底面（z=-1 m）对齐，
        // 作为 CSM 阴影接收体；材质下标与 ensure_materials 中的追加顺序一致。
        let ground = level
            .spawn_actor_with_transform(
                "csm-ground",
                Transform {
                    position: mvec_to_cm(Vec3::new(0.0, 0.0, -1.05)),
                    scale: Vec3::new(m_to_cm(30.0), m_to_cm(30.0), m_to_cm(0.1)),
                    ..Default::default()
                },
            )
            .expect("创建地面 Actor 失败");
        level.set_parent(ground, root).expect("地面挂载失败");
        props.push((ground, Prop::Cube, props.len()));

        let mut camera = Camera {
            position: mvec_to_cm(Vec3::new(-12.0, -10.0, 8.0)),
            ..Default::default()
        };
        camera.look_at(Vec3::ZERO);

        Self {
            level,
            props,
            center,
            audio_handle: None,
            asset_ready_reported: false,
            hdr_handle: None,
            environment_applied: false,
            glb_mesh_asset: None,
            glb_material_asset: None,
            glb_albedo_asset: None,
            glb_mesh: None,
            glb_material: None,
            glb_actor: None,
            glb_aabb: None,
            glb_ready: false,
            glb_failed: false,
            meshes: None,
            mesh_failed: false,
            debug_cube: None,
            debug_sphere: None,
            debug_meshes_failed: false,
            materials: Vec::new(),
            materials_failed: false,
            demo_texture: None,
            demo_texture_failed: false,
            camera,
            camera_controller: CameraController::default(),
            looking: false,
            stats_enabled,
            graph_dump,
            pass_time_total: Vec::new(),
            pass_time_frames: 0,
            last_submitted: 0,
            fps: if headless {
                fps_demo::FpsDemo::without_persistence()
            } else {
                fps_demo::FpsDemo::new()
            },
            hud_print_timer: 0.0,
        }
    }

    /// 惰性上传物理调试形状的常驻网格；失败后不每帧重试。
    fn ensure_debug_meshes(&mut self, ctx: &mut EngineContext) {
        if self.debug_meshes_failed || (self.debug_cube.is_some() && self.debug_sphere.is_some()) {
            return;
        }
        if self.debug_cube.is_none() {
            match ctx.renderer.create_mesh(&miriya_engine::render::cube()) {
                Ok(handle) => self.debug_cube = Some(handle),
                Err(error) => {
                    eprintln!("调试立方体网格上传失败：{error}");
                    self.debug_meshes_failed = true;
                    return;
                }
            }
        }
        if self.debug_sphere.is_none() {
            match ctx
                .renderer
                .create_mesh(&miriya_engine::render::sphere(1.0, 12, 8))
            {
                Ok(handle) => self.debug_sphere = Some(handle),
                Err(error) => {
                    eprintln!("调试球体网格上传失败：{error}");
                    self.debug_meshes_failed = true;
                }
            }
        }
    }

    /// 惰性上传 8×8 棋盘贴图，供一个演示材质验证采样路径（M5 批次 B）。
    fn ensure_demo_texture(&mut self, ctx: &mut EngineContext) {
        if self.demo_texture.is_some() || self.demo_texture_failed {
            return;
        }
        let mut rgba = Vec::with_capacity(8 * 8 * 4);
        for y in 0..8 {
            for x in 0..8 {
                let shade = if (x + y) % 2 == 0 { 245 } else { 25 };
                rgba.extend_from_slice(&[shade, shade, shade, 255]);
            }
        }
        let data = match TextureData::from_rgba8(8, 8, rgba) {
            Ok(data) => data,
            Err(error) => {
                eprintln!("演示纹理数据非法：{error}");
                self.demo_texture_failed = true;
                return;
            }
        };
        match ctx.renderer.create_texture(&data) {
            Ok(handle) => self.demo_texture = Some(handle),
            Err(error) => {
                eprintln!("演示纹理上传失败：{error}");
                self.demo_texture_failed = true;
            }
        }
    }

    /// GLB 三份资产就绪后一次性提升为 GPU 资源并切换演示场景。
    fn try_promote_glb_scene(&mut self, ctx: &mut EngineContext) {
        if self.glb_ready || self.glb_failed {
            return;
        }
        let (Some(mesh_asset), Some(material_asset), Some(albedo_asset)) = (
            self.glb_mesh_asset,
            self.glb_material_asset,
            self.glb_albedo_asset,
        ) else {
            return;
        };
        let load_failure = [mesh_asset.id(), material_asset.id(), albedo_asset.id()]
            .into_iter()
            .find_map(|id| match ctx.assets.state(id) {
                Some(AssetState::Failed(error)) => Some(error.clone()),
                _ => None,
            });
        if let Some(error) = load_failure {
            self.fail_glb_scene(&format!("GLB 资产加载失败：{error}"));
            return;
        }
        let Some((mesh_data, material_data, albedo_data)) = (|| {
            Some((
                ctx.assets.get(mesh_asset)?.clone(),
                *ctx.assets.get(material_asset)?,
                ctx.assets.get(albedo_asset)?.clone(),
            ))
        })() else {
            return;
        };

        let texture_data = match TextureData::from_rgba8(
            albedo_data.width,
            albedo_data.height,
            albedo_data.rgba.clone(),
        ) {
            Ok(data) => data,
            Err(error) => {
                self.fail_glb_scene(&format!("GLB 纹理数据非法：{error}"));
                return;
            }
        };
        let texture = match ctx.renderer.create_texture(&texture_data) {
            Ok(handle) => handle,
            Err(error) => {
                self.fail_glb_scene(&format!("GLB 纹理上传失败：{error}"));
                return;
            }
        };
        let mesh = match ctx.renderer.create_mesh(&mesh_data) {
            Ok(handle) => handle,
            Err(error) => {
                ctx.renderer.destroy_texture(texture);
                self.fail_glb_scene(&format!("GLB 网格上传失败：{error}"));
                return;
            }
        };
        let material = match ctx
            .renderer
            .create_material(&material_data.with_albedo(texture))
        {
            Ok(handle) => handle,
            Err(error) => {
                ctx.renderer.destroy_mesh(mesh);
                ctx.renderer.destroy_texture(texture);
                self.fail_glb_scene(&format!("GLB 材质创建失败：{error}"));
                return;
            }
        };

        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for vertex in &mesh_data.vertices {
            for axis in 0..3 {
                min[axis] = min[axis].min(vertex.position[axis]);
                max[axis] = max[axis].max(vertex.position[axis]);
            }
        }
        let center = Vec3::new(
            (min[0] + max[0]) * 0.5,
            (min[1] + max[1]) * 0.5,
            (min[2] + max[2]) * 0.5,
        );
        let half_extent = Vec3::new(
            (max[0] - min[0]) * 0.5,
            (max[1] - min[1]) * 0.5,
            (max[2] - min[2]) * 0.5,
        );

        let actor = match self.level.spawn_actor_with_transform(
            "glb-scene",
            Transform {
                position: Vec3::ZERO,
                scale: Vec3::ONE,
                ..Default::default()
            },
        ) {
            Ok(actor) => actor,
            Err(error) => {
                ctx.renderer.destroy_material(material);
                ctx.renderer.destroy_mesh(mesh);
                ctx.renderer.destroy_texture(texture);
                self.fail_glb_scene(&format!("GLB 场景 Actor 创建失败：{error}"));
                return;
            }
        };

        self.glb_mesh = Some(mesh);
        self.glb_material = Some(material);
        self.glb_actor = Some(actor);
        self.glb_aabb = Some(Aabb::from_center_half_extent(center, half_extent));
        self.glb_ready = true;
        println!("GLB 场景已就绪：demo/demo_scene.miasset");
    }

    fn fail_glb_scene(&mut self, message: &str) {
        self.glb_failed = true;
        eprintln!("{message}；沿用程序化场景");
    }

    /// 惰性创建全部材质（顺序与 `props` 的材质下标对应）。
    fn ensure_materials(&mut self, ctx: &mut EngineContext) {
        if !self.materials.is_empty() || self.materials_failed {
            return;
        }
        self.ensure_demo_texture(ctx);
        let mut list = Vec::with_capacity(12);
        // 阵列立方体：metallic 列向 0→1、roughness 行向 0.15→1（8 个，中心留给圆环）。
        for (row, x) in [-3.0_f32, 0.0, 3.0].into_iter().enumerate() {
            for (column, y) in [-3.0_f32, 0.0, 3.0].into_iter().enumerate() {
                if row == 1 && column == 1 {
                    continue; // 中心留给圆环，跳过（与 props 生成顺序一致）
                }
                let _ = (x, y);
                list.push(MaterialData::new(
                    [0.85, 0.85, 0.9, 1.0],
                    column as f32 * 0.5,
                    0.15 + 0.425 * row as f32,
                    [0.0; 3],
                ));
            }
        }
        // 自转圆环：抛光金属。
        list.push(MaterialData::new(
            [1.0, 0.77, 0.34, 1.0],
            1.0,
            0.25,
            [0.0; 3],
        ));
        // 粗糙塑料球。
        list.push(MaterialData::new([0.8, 0.2, 0.2, 1.0], 0.0, 0.9, [0.0; 3]));
        // 自发光球。
        list.push(MaterialData::new(
            [0.05, 0.05, 0.05, 1.0],
            0.0,
            0.5,
            [0.1, 0.45, 0.4],
        ));
        // M5 批次 F：哑光中性地面，便于观察物体投影与 PCF 边缘。
        list.push(MaterialData::new(
            [0.42, 0.44, 0.48, 1.0],
            0.0,
            0.95,
            [0.0; 3],
        ));

        // 下标 9 是粗糙塑料球：贴上棋盘格后纹理效果肉眼可辨；其余材质验证默认纹理回退。
        if let Some(handle) = self.demo_texture
            && let Some(data) = list.get_mut(9)
        {
            *data = data.with_albedo(handle);
        }

        for data in &list {
            match ctx.renderer.create_material(data) {
                Ok(handle) => self.materials.push(handle),
                Err(error) => {
                    eprintln!("材质创建失败：{error}");
                    self.materials_failed = true;
                    self.materials.clear();
                    return;
                }
            }
        }
    }
}
impl AppState for Game {
    fn on_start(&mut self, ctx: &mut EngineContext) {
        println!(
            "游戏启动，Actor 数：{}，窗口：{}x{}，渲染后端：{:?}",
            self.level.actor_count(),
            ctx.renderer.size().0,
            ctx.renderer.size().1,
            ctx.renderer.status()
        );
        // M4：资产根目录相对仓库；cook 产物缺失时走程序化回退，不阻塞启动。
        ctx.assets.set_root("assets");
        match ctx.assets.load::<AudioAsset>("demo/tone.miasset") {
            Ok(handle) => {
                self.audio_handle = Some(handle);
                println!("资产请求已提交：demo/tone.miasset");
            }
            Err(error) => eprintln!("资产请求失败：{error}"),
        }
        match ctx.assets.load::<HdrAsset>("demo/studio.miasset") {
            Ok(handle) => {
                self.hdr_handle = Some(handle);
                println!("资产请求已提交：demo/studio.miasset");
            }
            Err(error) => eprintln!("HDR 环境资产请求失败（使用半球环境项）：{error}"),
        }
        // M5 批次 G：GLB cook 产物缺失时保留程序化场景，不阻塞启动。
        for path in [
            "demo/demo_scene.miasset",
            "demo/demo_scene.material.miasset",
            "demo/demo_scene.albedo.miasset",
        ] {
            let result = match path {
                "demo/demo_scene.miasset" => ctx
                    .assets
                    .load::<MeshAsset>(path)
                    .map(|handle| self.glb_mesh_asset = Some(handle)),
                "demo/demo_scene.material.miasset" => ctx
                    .assets
                    .load::<MaterialAsset>(path)
                    .map(|handle| self.glb_material_asset = Some(handle)),
                _ => ctx
                    .assets
                    .load::<ImageAsset>(path)
                    .map(|handle| self.glb_albedo_asset = Some(handle)),
            };
            if let Err(error) = result {
                self.glb_failed = true;
                eprintln!("GLB 场景资产请求失败（沿用程序化场景）：{path}：{error}");
            } else {
                println!("资产请求已提交：{path}");
            }
        }
        // RenderGraph 依赖图 dump 初始化后仍可开关（每帧覆盖写 render_graph.dot）。
        if self.graph_dump {
            ctx.renderer.set_graph_dump(true);
        }
        // M7：注册 FPS 闭环的语义动作（WASD 移动/鼠标视角/左键开火），并尝试恢复存档。
        self.fps.register_actions(&mut ctx.mapping);
        self.fps.load_slot();
    }

    fn on_update(&mut self, ctx: &mut EngineContext, dt: f32) {
        if !self.asset_ready_reported
            && let Some(handle) = self.audio_handle
            && ctx.assets.get(handle).is_some()
        {
            println!("异步资产已就绪：demo/tone.miasset");
            self.asset_ready_reported = true;
        }
        if !self.environment_applied
            && let Some(handle) = self.hdr_handle
        {
            // 资产层只产出线性 HDR 数据；渲染层负责转换为 GPU 纹理并预计算 IBL。
            let built = ctx.assets.get(handle).map(|hdr| {
                let bytes = hdr.to_rgba16f_bytes();
                TextureData::new(
                    ImageFormat::R16G16B16A16Sfloat,
                    hdr.width,
                    hdr.height,
                    vec![MipRange {
                        offset: 0,
                        length: bytes.len(),
                    }],
                    bytes,
                )
            });
            if let Some(result) = built {
                match result {
                    Ok(data) => match ctx.renderer.set_environment(&data) {
                        Ok(()) => println!("IBL 环境贴图已就绪：demo/studio.miasset"),
                        Err(error) => eprintln!("IBL 初始化失败：{error}"),
                    },
                    Err(error) => eprintln!("HDR 数据转换失败：{error}"),
                }
                self.environment_applied = true;
            }
        }
        self.try_promote_glb_scene(ctx);
        // 右键按住捕获光标并控制视角；失焦时平台层会清空鼠标状态，自动释放。
        if ctx.input.just_mouse_pressed(MouseButton::Right) {
            self.looking = true;
            ctx.set_cursor_captured(true);
        }
        if self.looking && !ctx.input.is_mouse_down(MouseButton::Right) {
            self.looking = false;
            ctx.set_cursor_captured(false);
        }

        let look_delta = if self.looking {
            ctx.mapping.axis2d(LOOK_ACTION, &ctx.input)
        } else {
            Vec2::ZERO
        };
        let movement = ctx.mapping.axis2d(MOVE_ACTION, &ctx.input);
        let move_right = movement.x;
        let move_forward = movement.y;
        let move_up = ctx.mapping.axis(VERTICAL_ACTION, &ctx.input);
        let boost = ctx.mapping.is_active(BOOST_ACTION, &ctx.input);
        self.camera_controller.update(
            &mut self.camera,
            dt,
            CameraInput {
                move_forward,
                move_right,
                move_up,
                look_delta,
                boost,
            },
        );

        // 中心圆环自转；GLB 场景就绪后不再驱动程序化道具。
        if !self.glb_ready {
            let elapsed = ctx.time.elapsed_secs();
            self.level
                .update_transform(self.center, |transform| {
                    transform.rotation =
                        Quat::from_rotation_z(elapsed * 0.6) * Quat::from_rotation_y(elapsed * 0.4);
                })
                .expect("更新圆环 Actor 变换失败");
        }

        // M7：推进 FPS 闭环（开火/受击/重开），并按节流打印最小 HUD 文本。
        // 开火/受击/重开从语义动作迁移而来；移动仍复用上方既有相机控制。
        let hud_update = self.fps.update(&ctx.mapping, &ctx.input, dt);
        self.hud_print_timer += dt;
        if self.hud_print_timer >= 0.5
            && let Some(line) = hud_update
        {
            println!("[HUD] {line}");
            self.hud_print_timer = 0.0;
        }

        // Esc 或点击关闭按钮均通过 request_exit 退出
        if ctx.input.just_pressed(KeyCode::Escape) {
            ctx.request_exit();
        }
    }

    fn on_render(&mut self, ctx: &mut EngineContext) {
        if !self.glb_ready {
            if self.meshes.is_none() && !self.mesh_failed {
                let cube = ctx.renderer.create_mesh(&miriya_engine::render::cube());
                let sphere = ctx
                    .renderer
                    .create_mesh(&miriya_engine::render::sphere(1.0, 32, 16));
                let torus = ctx
                    .renderer
                    .create_mesh(&miriya_engine::render::torus(1.6, 0.55, 48, 24));
                match (cube, sphere, torus) {
                    (Ok(cube), Ok(sphere), Ok(torus)) => {
                        self.meshes = Some((cube, sphere, torus));
                    }
                    (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => {
                        eprintln!("网格上传失败：{error}");
                        self.mesh_failed = true;
                    }
                }
            }
            self.ensure_materials(ctx);
        }

        // extract 边界：先烘焙层级世界矩阵，渲染层只接收纯数据。
        let world_transforms = match self.level.world_transforms() {
            Ok(transforms) => transforms,
            Err(error) => {
                eprintln!("层级世界变换失败：{error}");
                self.last_submitted = 0;
                WorldTransforms::default()
            }
        };

        // M5 批次 B：暖方向光 + 冷点光，验证 set 2 光照 UBO 的多光源效果。
        // Vulkan 回退路径会忽略这两盏灯（详见 M5 计划 §9）。
        // M5 批次 F：方向光压低到更斜的角度，让地面投影在默认机位清晰可辨。
        const SUN_DIRECTION: [f32; 3] = [-0.45, 0.75, 0.45];
        ctx.renderer.set_lights(&[
            LightData {
                direction: SUN_DIRECTION,
                ..LightData::default()
            },
            LightData {
                kind: LightKind::Point,
                direction: [0.0; 3],
                position: mvec_to_cm(Vec3::new(2.0, -1.0, 2.0)).to_array(),
                color: [0.6, 1.2, 3.0],
                // Gate 2 目视遗留：原强度 4 在默认机位不可辨，提升到 40 并靠近物体后补光可见。
                intensity: 40.0,
            },
        ]);

        ctx.renderer.begin_frame([0.02, 0.02, 0.04, 1.0]);

        let (width, height) = ctx.renderer.size();
        let aspect = width.max(1) as f32 / height.max(1) as f32;
        ctx.renderer.set_camera(CameraFrame {
            view_proj: self.camera.view_projection(aspect),
            camera_position: self.camera.position.to_array(),
        });

        // M5 批次 F：按当前相机与方向光生成 4 级 CSM。split 为阴影距离上的归一化分段，
        // 阴影距离 200 m（ADR-0003 世界单位厘米）；临时环境变量仅用于目视 A/B。
        const SHADOW_SPLITS: [f32; 4] = [0.05, 0.15, 0.40, 1.0];
        const SHADOW_DISTANCE: f32 = 20_000.0;
        let cascade_matrices = self.camera.shadow_cascade_matrices(
            aspect,
            Vec3::new(SUN_DIRECTION[0], SUN_DIRECTION[1], SUN_DIRECTION[2]),
            SHADOW_DISTANCE,
            &SHADOW_SPLITS,
        );
        let shadows = ShadowData {
            enabled: true,
            cascades: std::array::from_fn(|index| ShadowCascadeData {
                light_view_proj: cascade_matrices[index],
                split_far: SHADOW_SPLITS[index] * SHADOW_DISTANCE,
            }),
            // 正交深度范围 0..40000 cm，0.00002 ≈ 0.8 cm，避免大偏置吃掉阴影。
            bias: 0.00002,
            normal_bias: 1.0,
        };
        ctx.renderer.set_shadows(&shadows);

        // 视锥剔除（R-13，ADR-0004 决策 6）：extract 侧用世界矩阵变换局部 AABB 后测试，
        // 渲染层不感知层级与剔除；GLB 场景同样按导入顶点生成局部包围盒。
        let frustum = Frustum::from_view_proj(self.camera.view_projection(aspect));
        if self.glb_ready {
            self.last_submitted = 0;
            if let (Some(actor), Some(mesh), Some(material), Some(local_aabb)) = (
                self.glb_actor,
                self.glb_mesh,
                self.glb_material,
                self.glb_aabb,
            ) && let Some(world_matrix) = world_transforms.get(actor)
            {
                let aabb = local_aabb.transformed(world_matrix);
                if frustum.intersects_aabb(&aabb) {
                    ctx.renderer.submit_with_material(
                        mesh,
                        material,
                        InstanceData {
                            model: world_matrix,
                            tint: [1.0, 1.0, 1.0, 1.0],
                        },
                    );
                    self.last_submitted = 1;
                }
            }
        } else if let Some((cube_mesh, sphere_mesh, torus_mesh)) = self.meshes {
            let mut submitted = 0_usize;
            for (actor, prop, material_index) in self.props.iter().copied() {
                let Some(world_matrix) = world_transforms.get(actor) else {
                    continue;
                };
                let unit_half = match prop {
                    Prop::Cube => Vec3::splat(0.5),
                    Prop::Sphere => Vec3::splat(1.0),
                    // 圆环主半径 1.6 + 管半径 0.55（XY），Z 向厚 0.55。
                    Prop::Torus => Vec3::new(2.15, 2.15, 0.55),
                };
                let local_aabb = Aabb::from_center_half_extent(Vec3::ZERO, unit_half);
                let aabb = local_aabb.transformed(world_matrix);
                if !frustum.intersects_aabb(&aabb) {
                    continue;
                }
                let mesh = match prop {
                    Prop::Cube => cube_mesh,
                    Prop::Sphere => sphere_mesh,
                    Prop::Torus => torus_mesh,
                };
                let instance = InstanceData {
                    model: world_matrix,
                    tint: [1.0, 1.0, 1.0, 1.0],
                };
                if let Some(&material) = self.materials.get(material_index) {
                    ctx.renderer.submit_with_material(mesh, material, instance);
                } else {
                    ctx.renderer.submit(mesh, instance);
                }
                submitted += 1;
            }
            self.last_submitted = submitted;
        } else {
            self.last_submitted = 0;
        }

        // M6 批次 C：物理调试形状只在当前帧有效，必须同帧转换并提交，不缓存引用。
        self.ensure_debug_meshes(ctx);
        let mut debug_submitted = 0_usize;
        if let (Some(cube), Some(sphere)) = (self.debug_cube, self.debug_sphere) {
            for shape in ctx
                .physics
                .debug_shapes()
                .iter()
                .take(debug_shapes::MAX_DEBUG_SHAPES)
            {
                let Some((kind, instance)) = debug_shapes::instance_for(shape) else {
                    continue;
                };
                let mesh = match kind {
                    debug_shapes::DebugMesh::Cube => cube,
                    debug_shapes::DebugMesh::Sphere => sphere,
                };
                ctx.renderer.submit(mesh, instance);
                debug_submitted += 1;
            }
        }
        self.last_submitted += debug_submitted;

        ctx.renderer.end_frame();

        // --stats：回读 GPU pass 耗时进 FrameStats，累计并每 300 帧输出快照。
        if self.stats_enabled {
            let timings: Vec<(String, f32)> = ctx.renderer.pass_timings().to_vec();
            if !timings.is_empty() {
                self.pass_time_frames += 1;
                for (name, ms) in &timings {
                    match self
                        .pass_time_total
                        .iter_mut()
                        .find(|(total_name, _)| total_name == name)
                    {
                        Some((_, total)) => *total += f64::from(*ms),
                        None => self.pass_time_total.push((name.clone(), f64::from(*ms))),
                    }
                }
            }
            ctx.stats.gpu_pass_timings = timings;
            if ctx.stats.frames > 0 && ctx.stats.frames % 300 == 0 {
                let snapshot = if ctx.stats.gpu_pass_timings.is_empty() {
                    "GPU pass：无数据".to_string()
                } else {
                    let parts: Vec<String> = ctx
                        .stats
                        .gpu_pass_timings
                        .iter()
                        .map(|(name, ms)| format!("{name}: {ms:.3} ms"))
                        .collect();
                    format!("GPU pass：{}", parts.join("，"))
                };
                println!(
                    "[stats] 帧 {}，FPS {:.1}，提交实例 {}，{}",
                    ctx.stats.frames, ctx.stats.fps, self.last_submitted, snapshot
                );
            }
        }
    }

    fn on_exit(&mut self, ctx: &mut EngineContext) {
        // M7：退出时保存 FPS 闭环状态到单槽位存档。
        self.fps.save_slot();
        println!(
            "游戏退出：共 {} 帧，平均 {:.1} FPS",
            ctx.stats.frames, ctx.stats.fps
        );
        if self.stats_enabled && self.pass_time_frames > 0 {
            println!("GPU pass 平均耗时（{} 帧统计）：", self.pass_time_frames);
            for (name, total) in &self.pass_time_total {
                println!(
                    "  {name}: {:.3} ms",
                    total / f64::from(self.pass_time_frames)
                );
            }
        }
        if let Some(error) = ctx.renderer.frame_error() {
            eprintln!("渲染帧错误：{error}");
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let headless = args.iter().any(|arg| arg == "--headless");
    let max_frames = parse_arg(&args, "--frames");
    let width = parse_arg(&args, "--width")
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(1280);
    let height = parse_arg(&args, "--height")
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(720);
    let validation = if args.iter().any(|arg| arg == "--no-validation") {
        false
    } else if args.iter().any(|arg| arg == "--validation") {
        true
    } else {
        EngineConfig::default().validation
    };
    let stats_enabled = args.iter().any(|arg| arg == "--stats");
    let graph_dump = args.iter().any(|arg| arg == "--graph-dump");
    let backend = parse_backend(&args);

    let config = EngineConfig {
        title: "Miriya Demo".to_string(),
        width,
        height,
        max_frames,
        target_fps: if headless { 0 } else { 60 },
        validation,
        backend,
    };
    let engine = miriya_engine::Engine::new(config);
    let mut game = Game::new(stats_enabled, graph_dump, headless);

    if headless {
        engine.run_headless(&mut game, max_frames.unwrap_or(1000));
    } else {
        engine.run(&mut game);
    }
}

/// 解析 `--backend=wgpu|vulkan|auto` / `--backend wgpu`。
fn parse_backend(args: &[String]) -> BackendPreference {
    let value = parse_str_arg(args, "--backend").map(str::to_ascii_lowercase);
    match value.as_deref() {
        Some("wgpu") => BackendPreference::Wgpu,
        Some("vulkan") => BackendPreference::Vulkan,
        Some("auto") | None => BackendPreference::Auto,
        Some(other) => {
            eprintln!("未知渲染后端 {other}，回退到 auto");
            BackendPreference::Auto
        }
    }
}

fn parse_str_arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=");
    for (index, arg) in args.iter().enumerate() {
        if let Some(value) = arg.strip_prefix(&prefix) {
            return Some(value);
        }
        if arg == name {
            return args.get(index + 1).map(String::as_str);
        }
    }
    None
}

/// 解析 `--frames N` / `--frames=N`。
fn parse_arg(args: &[String], name: &str) -> Option<u64> {
    let prefix = format!("{name}=");
    for (i, arg) in args.iter().enumerate() {
        if let Some(value) = arg.strip_prefix(&prefix) {
            return value.parse().ok();
        }
        if arg == name {
            return args.get(i + 1).and_then(|v| v.parse().ok());
        }
    }
    None
}
