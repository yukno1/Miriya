# M6 任务清单（物理接口：引擎侧胶水 → 场景组件 → 调试渲染 → 外部后端接入）

- 日期：2026-12-11（批次 A 计划与复核同日完成）
- 状态：**批次 A 完成**（固定步胶水、句柄表、查询/事件/调试转发、主循环接入与 mock 契约测试通过；Gate 1–4/6 通过）；批次 B–D 待执行，Gate 5 开销基准留待批次 C。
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
| **B** | `mir-scene` 物理组件与 Actor/Body 同步、场景快照中的物理引用 | A | 场景保存/加载后物理关联一致；无求解器 |
| **C** | 调试形状提交渲染层（仅可视化数据）、criterion 开销基准 | A | Gate 5；渲染校验层不退化 |
| **D** | 外部后端接入示例文档、ADR 状态收口、README 里程碑更新 | A–C | Gate 全过；外部作者可按文档接入 |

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

## 5. 验证记录

- `cargo fmt --all -- --check`、`git diff --check` 通过；`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿。
- `cargo test -p miriya-integration-tests --test physics_contract`：3 项通过，含 mock 后端 `assert_backend_contract`。
- `cargo run -- --headless --frames 1000 --no-validation --stats`：GLB 场景就绪并提交 1 实例，1000 帧无异常。
- `cargo run -- --backend wgpu --frames 120 --stats --validation --graph-dump`：55.2 FPS，19 条 pass 均有耗时，校验层 0 error；`render_graph.dot` 无内容差异。
- 新增 `unsafe` 为零；仓库内仍无物理求解器，mock 后端只在 `tests/` 中存在。

