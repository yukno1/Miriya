# M6 任务清单（物理接口：引擎侧胶水 → 场景组件 → 调试渲染 → 外部后端接入）

- 日期：2026-12-11（批次 A 计划与复核同日完成）
- 状态：**批次 A–D 完成**（固定步胶水、句柄表、查询/事件/调试转发、主循环接入、场景物理组件与快照 v2、调试形状应用侧提交、criterion 开销基准与外部后端接入示例全部通过；Gate 1–6 通过，Gate 5 按 dev profile 达标）；M6 收口，下一步 M7。
- 上游依据：`README.md` §8.2（M6）/ §9.9、`docs/adr/0008-物理后端接口.md`、`docs/adr/0003-坐标系与单位约定.md`。
- 约束：仓库内**不实现物理求解器**；`PhysicsBackend` 契约保持厘米 / Z-up / 左手系，外部后端可显式适配其他约定；
  运行时 crate 不得依赖任何具体物理引擎；固定步 `dt` 上限 100 ms（README §5.5）。

## 1. 目标与 Gate

**M6 目标**：让外部物理后端可按统一契约接入，并由引擎负责固定步、句柄表、查询转发、事件/调试收集与坐标转换助手。

**Gate（全部满足才算 M6 达成）**

1. `PhysicsRuntime` 固定步调度可验证：dt 截断、累加器余量、单帧步数上限、世界生命周期。
2. 世代句柄表与查询转发可验证：owner ↔ Body、Collider → Body、陈旧句柄失败、ray/sweep/overlap 转发。
3. 可复用 `assert_backend_contract` 被测试专用 mock 后端通过；mock 后端不进入生产 crate。
4. 外部后端按 `PhysicsPlugin` 接入可运行；坐标转换只在 `mir-physics::interop` 且有单元测试。
5. 引擎侧调度/查询开销 ≤ 0.2 ms（批次 C 基准），不含后端求解时间。
6. 全程回归：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、
   `cargo test --workspace` 全绿；headless 1000 帧与 wgpu 校验层不退化。

## 2. 现状核对

| # | 事实 | 位置 | 对 M6 的影响 |
|---|---|---|---|
| 1 | `PhysicsBackend` 契约、`PhysicsPlugin`、`FixedStep`、世代句柄、`NullPhysicsBackend`、`assert_backend_contract` 均已存在且单测通过 | `crates/mir-physics/src/{backend,handle,null,contract}.rs` | 不重复定义契约，只补运行时 |
| 2 | 契约要求后端直接使用引擎坐标（厘米/Z-up/左手系）；ADR-0003/0008 又要求物理边界转换集中在 interop | `backend.rs:237`、`docs/adr/0008...:18` | 运行时不静默翻转；提供显式 `interop` 助手供外部适配 |
| 3 | `EngineContext` 只有 time/input/renderer/assets/stats，主循环 `tick` 只做资产 poll、时间、逻辑、渲染 | `crates/mir-core/src/lib.rs:55-63,122-144` | 批次 A 增加 `physics` 字段并在 `on_update` 前推进固定步 |
| 4 | `miriya-engine` 门面尚未导出物理 crate | `crates/miriya-engine/src/lib.rs:20-32` | 增加 `pub use mir_physics as physics` |
| 5 | `mir-scene` 无物理组件；`Level` 以 `ActorId: u64` 稳定索引 Actor | `crates/mir-scene/src/actor.rs:7`、`scene.rs:21-28` | 批次 B 再接 Actor ↔ Body，句柄表先用 `u64` owner 避免反向依赖 |
| 6 | `tests/` 已有跨 crate 集成测试包与 golden 测试 | `tests/Cargo.toml`、`tests/scene_roundtrip.rs` | mock 后端测试放这里，不污染生产 crate |

## 3. 批次划分

| 批次 | 内容 | 依赖 | 验收 |
|---|---|---|---|
| **A** | `PhysicsRuntime`（固定步/句柄表/查询/事件/调试/插件安装）、显式 interop、主循环与门面接入、mock 契约测试 | 已有契约 | Gate 1–4、6 |
| **B ✅** | `mir-scene` 物理组件与 Actor/Body 同步、场景快照中的物理引用 | A | 场景保存/加载后物理关联一致；无求解器 |
| **C ✅** | 调试形状提交渲染层（仅可视化数据）、criterion 开销基准 | A | Gate 5 达标（dev profile）；渲染校验层不退化 |
| **D ✅** | 外部后端接入示例文档、ADR 状态收口、README 里程碑更新 | A–C | Gate 全过；外部作者可按文档接入 |

## 4. 批次 A 实施记录

- 新增 `crates/mir-physics/src/runtime.rs`：`PhysicsRuntime` 以 `FixedStep` 累加 dt（上限 100 ms），
  单帧最多 8 步，余量跨帧保留；固定步后汇总接触事件、缓存调试形状；转发世界/刚体/碰撞体/查询/状态接口；
  `use_plugin` 复用现有 `PhysicsPlugin::create_backend()`；世界存在时拒绝替换后端。
- 新增 `crates/mir-physics/src/interop.rs`：Z-up ↔ Y-up 的向量、方向、四元数、变换与射线显式转换；
  四元数用同一基变换做共轭，单测锁定轴映射与往返一致性。
- `crates/mir-core`：`EngineContext.physics` 默认 `NullPhysicsBackend` + 60 Hz、未创建世界；
  `tick` 在 `app.on_update` 前推进固定步，错误经 `mir_log::error!` 上报。
- `crates/miriya-engine`：门面导出 `physics`。
- `tests/physics_contract.rs`：测试专用 `MockPhysicsBackend` 通过 `assert_backend_contract`，
  另验证 dt 截断/步数、接触事件只排空一次、调试形状收集、三类查询转发、句柄回收与插件安装。

## 5. 批次 B 实施记录

- `crates/mir-physics/src/runtime.rs`：新增 `attached_owners()`，供场景层清理已移除 Actor 的刚体映射。
- `crates/mir-scene/src/physics.rs`：新增 serde 友好的 `PhysicsBodyConfig`/`PhysicsColliderConfig`/`PhysicsBodySnapshot`、
  运行时 `PhysicsBody` 组件（保存句柄与已应用配置）与 `PhysicsSyncReport`；不实现求解器。
- `crates/mir-scene/src/scene.rs`：`Level` 暴露 `set_physics_body`/`remove_physics_body`/`physics_body` 和
  `sync_physics`：未创建世界时空操作；按 ActorId 对账新增/删除刚体；配置变更重建碰撞体；
  Static/Kinematic 推送世界变换，Dynamic 以父世界逆变换回写局部变换并保留 scale。
- `crates/mir-scene/src/serialize.rs`：`SceneSnapshot` 升到 `@v2`，`ActorSnapshot.physics` 保存配置而非世代句柄；
  加载后句柄为空，首次同步重建关联。
- `tests/physics_scene_sync.rs`：测试专用 mock 后端验证双向句柄映射、快照重建、静态推送/动态回写、
  配置变更重建、移除/销毁清理、无世界空操作与查询命中反查 Actor；mock 只在 `tests/` 中。

## 6. 验证记录

- `cargo fmt --all -- --check`、`git diff --check` 通过；`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿。
- `cargo test -p miriya-integration-tests --test physics_contract`：3 项通过，含 mock 后端 `assert_backend_contract`。
- 批次 B：`cargo test -p miriya-integration-tests --test physics_scene_sync`：5 项通过；`scene_roundtrip`：5 项通过，含快照 v2 物理配置往返。
- `cargo run -- --headless --frames 1000 --no-validation --stats`：GLB 场景就绪并提交 1 实例，1000 帧无异常。
- `cargo run -- --backend wgpu --frames 120 --stats --validation --graph-dump`：55.2 FPS，19 条 pass 均有耗时，校验层 0 error；`render_graph.dot` 无内容差异。
- 批次 B 回归：headless 1000 帧稳定；wgpu 120 帧 55.3 FPS，19 条 pass 均有耗时，校验层 0 error，`render_graph.dot` 无内容差异。
- 新增 `unsafe` 为零；仓库内仍无物理求解器，mock 后端只在 `tests/` 中存在。

## 7. 批次 C 实施记录

- `crates/mir-physics/benches/physics_overhead.rs`：新增 criterion 基准，覆盖 `advance`（有/无世界）、
  256 owner 句柄映射、三类查询转发与 64 个调试形状缓存；dev-only `ShapeBackend` 只返回固定形状，不实现求解。
- `crates/miriya-app/src/debug_shapes.rs`：把 `DebugShape` 转成 `(MeshKind, InstanceData)` 纯数据；
  `Line` 用细长立方体近似，`Box`/`Sphere` 复用常驻网格，颜色写入 `tint`，每帧上限 256；单测用合成形状覆盖三类映射。
- `crates/miriya-app/src/main.rs`：常驻创建调试立方体/球体网格；在场景提交后、`end_frame` 前同帧提交调试形状，
  提交数计入 `--stats` 的实例数；不新增 Pass、材质、公共 API 或坐标转换。
- `docs/adr/0008-物理后端接口.md` 已补记调试形状消费边界；`README.md` 的过期“批次 B 将接入”表述同步修正。
- 验证：`cargo test -p miriya-app debug_shapes` 6 项通过；`cargo bench --profile dev -p mir-physics --bench physics_overhead`
  测得 `advance_without_world` 23.8 ns、`advance_with_world_null_backend` 71.4 ns、`body_handle_mapping_256` 81.7 µs、
  `queries_null_backend` 143 ns、`debug_shape_cache_64` 299 ns；按每帧合计约 0.082 ms，满足 ≤ 0.2 ms。
  release profile 仍被本机 `proc-macro2` probe 目录 `os error 5` 阻断，已如实标注为 dev profile 数据。
- 回归：`cargo fmt --all -- --check`、`git diff --check`、`cargo clippy --workspace --all-targets -- -D warnings`、
  `cargo test --workspace` 全绿；headless 1000 帧 GLB 场景就绪并提交 1 实例；wgpu 120 帧 57.1 FPS、
  19 条 pass 均有耗时、校验层 0 error，`render_graph.dot` 无内容变化（Null 后端无调试形状）。
- `.gitignore` 增加 `crates/*/target/`，忽略 criterion 在 crate 目录生成的报告目录；仓库内仍无物理求解器，
  新增 `unsafe` 为零，mock/形状后端只在 `tests/` 与 `benches/` 中。

## 8. 批次 D 实施记录

- `docs/physics-backend-integration.md`：新增外部后端接入指南，覆盖 `PhysicsBackend` 契约清单、
  `PhysicsPlugin` / `PhysicsRuntime::use_plugin` 注入闭环（世界创建后替换被拒绝）、
  `mir_physics::interop` 的 Y-up 显式适配、`assert_backend_contract` 自检与 dev-only 边界；
  暂放 `docs/`，未来迁入规划中的 `docs/book/`。
- `tests/physics_backend_example.rs`：测试专用 `YUpAdapterBackend` 委托 `NullPhysicsBackend`，
  在边界转换位置/旋转/速度/形状/射线输入与命中法线/调试形状，不实现求解；`YUpAdapterPlugin`
  演示 `use_plugin` 注入、世界生命周期、owner↔Body 映射与 `advance`/事件/调试闭环。
  identity 四元数做保真，避免浮点误差触发契约自检的精确断言。
- `crates/mir-physics/src/lib.rs`：crate 级 doc test 增加插件注入片段；`tests/Cargo.toml` 注册活示例测试。
- `docs/adr/0008-物理后端接口.md`：补批次 D 落地记录，澄清 ADR 决策 5 的契约自检不是独立 crate，
  更新“后续”措辞；README 同步阶段、crate 表、§9.9、§11.7、§14 与里程碑，标记 M6 完成、下一步 M7。
- 验证：`cargo fmt --all -- --check`、`git diff --check`、`cargo clippy --workspace --all-targets -- -D warnings`、
  `cargo test --workspace` 全绿（仅既有 unused dependency 警告）；`cargo test -p miriya-integration-tests --test physics_backend_example`
  3 项通过；`cargo test --doc -p mir-physics` 2 项通过。
- 回归：headless 1000 帧 GLB 场景就绪并提交 1 实例；wgpu 120 帧 57.8 FPS，19 条 pass 均有耗时，
  校验层 0 error，`render_graph.dot` 无内容差异。Gate 5 沿用批次 C 的 dev profile 数据（约 0.082 ms），
  release 权限阻断如实保留。
- `cargo check --target x86_64-unknown-linux-gnu` 因本机未安装该 target（`E0463: can't find crate for core/std`）未能执行，
  属环境限制，非本批次代码问题；README §14 的既有说明继续适用。
- 新增 `unsafe` 为零，仓库内仍无物理求解器；示例后端只在 `tests/`，未改公共 API 或新增 workspace 成员。

