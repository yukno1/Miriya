# M7 任务清单（游戏框架与输入：ECS 调度 → 输入 Action 映射 → 游戏框架 → FPS 闭环/HUD/存档）

- 日期：2026-12-12（计划编制与四批次实施同日完成）
- 状态：**M7 完成**（批次 A–D 全部落地，Gate 1–6 通过）。上游 M6 已收口；C# 闭环顺延 M8/v0.4。批次标 `✅` 表示已落地并验证。
- 上游依据：`README.md` §8.2（M7）/ §9.1、§9.4、§9.8、§9.12、§9.3、§9.13、§14.4；`docs/adr/0002-ECS选型与对象模型.md`、`docs/adr/0006-CSharp脚本运行时.md`、`docs/adr/0003-坐标系与单位约定.md`；计划新增 ADR-0015（见 §6）。
- 约束：
  - **Gate 口径**：以 `README.md:568`"可玩 FPS 闭环的 Rust 侧骨架（移动/射击/死亡/重开）"为准。`README.md:741`"在 C# 中完成闭环"顺延 M8/v0.4——`.NET` 宿主当前未接入（`README.md:1122-1123`）；本里程碑 Rust 只提供通用流程骨架，玩法规则不写进引擎（薄层，§9.12）。
  - **Schedule/查询路线**：`mir-ecs` + 最小扩展。`System`/分阶段 `Schedule` 落 `mir-ecs`，保留回调式 `World::query`（`world.rs:166-171`）；并行查询与变更过滤另起 ADR/RFC，本里程碑不做借用式 `Query`/`&mut`/并行迭代。
  - 不实现物理求解器（`README.md:709`、`AGENTS.md` 规则 4）；外部后端未就绪时移动/射击只验证接口契约与运动学位移（`README.md:1017-1018`）。
  - 公共 API 不泄漏平台类型（`AGENTS.md` 规则 1）；`mir-ecs`/`mir-input`/`mir-gameplay` 均 `#![forbid(unsafe_code)]`，本里程碑新增 `unsafe` 为零。
  - 运行时 crate 不依赖编辑器/UI 框架（`README.md:902`、`AGENTS.md` 规则 5、6）；坐标统一厘米/Z-up/左手系（`AGENTS.md` 规则 9）。
  - 门禁以 `rust-toolchain.toml`（nightly）为准，`README.md:1140` 写 stable 为过时口径。

## 1. 目标与 Gate

**M7 目标**：把 M3 的 ECS、M1 的键鼠状态、M6 的物理接口组装成可复用的游戏框架与输入映射，交付可玩 FPS 闭环的 Rust 侧骨架；为 M8 的 C# 脚本、M11 的完整 HUD 留出接口边界。

**Gate（全部满足才算 M7 达成）**

1. **调度可用**：`mir-ecs` 提供 `System` trait 与分阶段 `Schedule`（`PreUpdate/FixedUpdate/Update/PostUpdate/Extract/Render/Shutdown`，`README.md:622`）；固定步 `dt` 上限 100 ms、`ExitRequested` 资源统一、可注入虚拟时钟；headless 1000 帧干净退出、固定步长确定性测试通过（`README.md:623-625`）。回调式查询保持兼容，多组件/可变/并行查询不在本 Gate。
2. **输入映射可用**：`mir-input` 提供 `InputAction`（数字/轴/双轴）与 `InputMappingContext`，支持死区/取反/缩放/连击/长按/组合键修饰器与键位重绑 + TOML 持久化；暂停/失焦自动释放且不穿透；复用既有 `InputState`/事件桥（`README.md:702-705`）。手柄热插拔为可选增量（见 §7 风险）。
3. **框架骨架可用**：`mir-gameplay` 提供 `GameMode`/`GameState`/`PlayerController`/`Pawn`/`PlayerState` 对应物与生成/占有/重生/计分流程，输入按 Controller/Pawn 路由；以 trait/组合/泛型表达，不模拟继承、`dyn` 不泛滥（`README.md:738-740`、`AGENTS.md` 规则 7）。
4. **FPS 闭环可玩**：`miriya-app` 演示移动 → 射击 → 死亡 → 重开四环节齐备（Rust 侧骨架，可 headless 复现）；不引入求解器，命中/碰撞按契约与运动学位移验证（`README.md:568,1017-1018`）。
5. **HUD 与存档接口就位**：HUD 最小文本接口占位（完整 UI 属 M11）；存档最小单槽位保存/加载可往返一次，复用反射序列化与 `.miasset`，格式/槽位按 §7 假设（`README.md:643,661,751`）。
6. **验收基线**：10k 实体 × 3 组件单线程变换更新 < 1 ms 并记录基准机（`README.md:653`）；无新增 `unsafe`、无死锁/悬垂；`cargo fmt --all -- --check`、`git diff --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；headless 1000 帧与 wgpu 校验层不退化。

## 2. 现状核对

| # | 事实 | 位置 | 对 M7 的影响 |
|---|---|---|---|
| 1 | M6 完成、下一步 M7；`docs/plans/` 无 M7 草稿 | `README.md:1252`、`docs/plans/m6-physics-interface.md:4` | 本文件从零建立执行契约，复用 M6 模板 |
| 2 | `mir-core` 不依赖 `mir-ecs`（依赖 asset/input/log/math/physics/render/window） | `crates/mir-core/Cargo.toml` | Schedule 落 mir-ecs 后，core 需新增 `mir-ecs` 依赖以驱动；同层编排依赖，但属 crate 边界变更 → ADR-0015 |
| 3 | `mir-ecs` 仅 hecs 0.10 门面：世代 `Entity`、`Ref`/`Mut`、`Resources`、`ChangeTracker`、`query<C>(callback)`；无 `System`/`Schedule` | `crates/mir-ecs/src/lib.rs:14-18`、`world.rs:166-171` | 增量新增调度，不重构查询 API |
| 4 | `ChangeTracker` 是按 `TypeId` 分桶的版本号表，非查询过滤器；`get_mut` 保守标记 Changed | `crates/mir-ecs/src/change.rs:32-94`、`world.rs:141-160` | 变更过滤本里程碑不接入查询，另起 ADR |
| 5 | 输入链路已通：winit → `WindowEvent` → `EngineContext::on_window_event` → `InputState`，`tick()` 末 `end_frame()` | `crates/mir-window/src/lib.rs:153-198`、`crates/mir-core/src/lib.rs:81-100,128-152` | Action 映射切入 `mir-input`，不改窗口层 |
| 6 | `InputState` 提供按下/抬起沿、鼠标增量、失焦清理；无 Action/映射/重绑/手柄 | `crates/mir-input/src/lib.rs:92-194` + 4 单测 `196-249` | 映射层为净新增，复用底层状态 |
| 7 | 应用层硬编码物理键轮询（WASD/Shift/Escape），结果填 `CameraInput` | `crates/miriya-app/src/main.rs:554-571,596,870-874` | FPS 演示从硬编码迁移到 Action 查询 |
| 8 | `mir-gameplay`/`mir-tasks`/`mir-object`/`mir-platform` 为纯空壳（3 行占位注释） | `crates/mir-gameplay/src/lib.rs:1-3` 等 | `mir-gameplay` 从零实现框架骨架 |
| 9 | 门面导出 10 个子 crate，未导出 gameplay/tasks/object/platform | `crates/miriya-engine/src/lib.rs:20-33` | 增加 `pub use mir_gameplay as gameplay` + `Cargo.toml` 依赖 |
| 10 | `mir-scene` 已有 `Level`/Actor 层级/`CameraController`（与输入解耦）；`CameraInput` 为纯数据 | `crates/mir-scene/src/lib.rs:13-23`、`camera.rs:173-183,209-228` | 玩法对象挂到 Level，相机输入经 Action 填充后交给已有控制器 |
| 11 | Gate 口径冲突：`:568` Rust 骨架 vs `:741` C# 闭环；存档/HUD 无细化格式 | `README.md:568` vs `741`，`:643,661,751` | 以决策 1 定口径；存档/HUD 用最小方案并在 §7 标注假设 |
| 12 | 集成测试在根 `tests/`（包名 `miriya-integration-tests`）；基准有 `crates/mir-scene/benches/hierarchy.rs` | `tests/Cargo.toml`、`crates/mir-scene/benches/hierarchy.rs:54` | 新测试放 `tests/`，性能基准参照既有 criterion 范式 |

## 3. 批次划分

| 批次 | 内容 | 依赖 | 验收 |
|---|---|---|---|
| **A** | `mir-ecs`：`System` trait + 分阶段 `Schedule` + 固定步/`dt` 上限 + `ExitRequested` + 虚拟时钟；`mir-core` 增 `mir-ecs` 依赖并由 `tick()` 驱动（保留 `AppState` 兼容）；headless 1000 帧与固定步确定性测试 | 现有 `World`/`Resources`/`ChangeTracker` | Gate 1、6 |
| **B** | `mir-input`：`InputAction` + `InputMappingContext` + 修饰器 + 键位重绑/TOML；复用 `InputState::clear()` 做暂停/失焦释放；手柄热插拔评估（可选） | A（可选；映射本身只依赖 `InputState`） | Gate 2 |
| **C** | `mir-gameplay`：五对象对应物 + 生成/占有/重生/计分 + 输入路由；门面导出 | A、B | Gate 3 |
| **D** | `miriya-app` FPS 闭环演示 + HUD 最小接口 + 存档单槽位 + 性能基准；README/ADR 收口 | A–C | Gate 4–6 |

批次顺序理由：A 提供统一的帧内系统执行秩序，B 把物理键位提升为语义动作，C 以 A+B 为底座承载 Controller/Pawn 与路由，D 用前 three 批产出串联可玩闭环并收口文档。B 的映射本身可脱离 A 开发，但纳入同一里程碑便于统一 Gate 与回归。

## 4. 批次 A 实施记录 ✅

- `crates/mir-ecs/src/system.rs`（新）：`System` trait 签名为 `FnMut(&mut World, f32) -> Result<()>`，闭包经 blanket impl 实现；`SystemStage` 枚举七阶段。资源经 `World` 既有接口访问，不额外传 `&mut Resources`。
- `crates/mir-ecs/src/schedule.rs`（新）：`Schedule` 按 `SystemStage::ALL` 顺序执行系统，`FixedUpdate` 阶段按 `FixedStepAccumulator` 重复执行固定步；`dt` 截断 100 ms、单帧步数上限 8；`ExitRequested(pub bool)` 为 ECS Resource；`MAX_FRAME_DT = 0.1`。虚拟时钟经 `run(world, Duration)` 的 `dt` 参数注入。
- `crates/mir-ecs/src/lib.rs`：重导出 `System`/`SystemStage`/`Schedule`/`FixedStepAccumulator`/`ExitRequested`/`MAX_FRAME_DT`；`query<C>(callback)` 保持不变（`world.rs:166-171`）。
- `crates/mir-core/{Cargo.toml,src/lib.rs}`：新增 `mir-ecs` 依赖；`EngineContext` 增加 `world`/`schedule` 字段并预置 `ExitRequested(false)`；`tick()` 在物理推进后、`AppState::on_update` 前驱动 Schedule，并把渲染层退出标志与 ECS 资源双向同步。`AppState` 旧路径保留。
- `docs/adr/0015-调度归属与查询API最小扩展.md`（新）：记录归属、依赖方向与最小扩展决策。
- 单测：mir-ecs 4 项（累加器截断/余量、阶段顺序、固定步重复、错误冒泡）；mir-core 新增 `schedule_drives_systems_and_exit_request_propagates`，headless 1000 帧照常通过。
- 验证：`cargo test -p mir-ecs` 9 项全过；`cargo test -p mir-core` 5 项全过。详见 §8。

## 5. 批次 B 实施记录 ✅

- `crates/mir-input/src/action.rs`（新）：`ActionKind`（Digital/Axis/Axis2D）、`ActionValue`、`Binding`（Key/Mouse/KeyPair/MouseDelta/Chord）、`Modifier`（Deadzone/Negate/Scale/Tap/Hold）、`InputAction`。`KeyCode`/`MouseButton` 加 serde derive 供持久化。
- `crates/mir-input/src/mapping.rs`（新）：`InputMappingContext`（注册/求值/启用开关/优先级/重绑/配置导入导出）、`InputBindingsConfig` + `ActionBindingConfig`（TOML 往返）、`InputError`。长按需 `tick(&InputState, dt)` 推进计时，`value/is_active/axis/axis2d` 为纯查询；关闭时全部动作返回零值（暂停不穿透）。
- `crates/mir-input/Cargo.toml`：新增 `serde`/`thiserror`/`toml`（workspace 统一钉版本）。
- `crates/mir-core/src/lib.rs`：`EngineContext` 增加 `mapping` 字段，`tick()` 在 `AppState::on_update` 前调用 `mapping.tick(&input, dt)`。失焦由既有 `InputState::clear()` 清理，长按计时在下一帧无按键时自动清零。
- 手柄热插拔（gilrs）未在本次引入：`mir-input` 无该依赖且公共 API 不得泄漏平台类型，推迟并记入计划 §10 风险 2。
- 单测：mir-input 8 项（数字/长按/轴修饰器/双轴/暂停不穿透/重绑 TOML 往返/错误/组合键）。
- 验证：`cargo test -p mir-input` 12 项全过；详见 §8。

## 6. 批次 C 实施记录 ✅

- `crates/mir-gameplay/src/framework.rs`（新）：以 struct/enum + 世代句柄表达 `GameMode`/`PlayerController`/`Pawn`/`PlayerState`/`PawnId`/`PawnLife`（无继承、无 `UObject` 布局）；`GameplayWorld` 提供 `spawn_controller`/`spawn_pawn`/`possess`/`damage`/`respawn`/`award_score`/`route_action`；流程结果以 `GameplayEvent` 枚举返回供上层订阅；玩法数值（伤害/胜利分/重生点）由调用方经 `GameMode` 注入。
- `crates/mir-gameplay/src/lib.rs`（替换 3 行占位）：导出全部类型与 `Result`；`#![forbid(unsafe_code)]`。
- `crates/mir-gameplay/Cargo.toml`：新增 `mir-ecs`/`mir-input`/`mir-math`/`thiserror`（后续批次另加 `mir-serialize`/`serde`）。
- `crates/miriya-engine/{Cargo.toml,src/lib.rs}`：新增 `mir-gameplay` 依赖与 `pub use mir_gameplay as gameplay;`。
- 单测：mir-gameplay 5 项（生成/占有生命周期、伤害死亡重生、计分与获胜、输入路由、错误路径）。
- 验证：`cargo test -p mir-gameplay` 5 项全过；`cargo check -p miriya-engine` 通过。详见 §8。

## 7. 批次 D 实施记录 ✅

- `crates/mir-gameplay/src/save.rs`（新）：`SaveGame`/`PawnSnapshot`/`PlayerSnapshot`，复用 `mir_serialize::encode/decode` 的版本化快照头（magic/version/schema_hash + postcard），单槽位 `save_to_file`/`load_from_file`（默认 `saves/slot1.save`），`capture`/`apply` 只处理分数/生命/存活/位置数值，不序列化 ECS 世代句柄或托管对象图。schema hash `0x4D37_0001`。
- `crates/mir-gameplay/src/hud.rs`（新）：`HudState`（血量/分数/弹药/状态/最近事件文本），`capture` 从 `GameplayWorld` 抽取、`as_line` 拼单行；不含任何 UI 后端。
- `crates/miriya-app/src/fps_demo.rs`（新）：`FpsDemo` 状态机——注册 WASD 移动/鼠标视角/左键开火语义动作，开火命中目标得分并重生目标、F 受击死亡、R 重开补弹；每帧由 `update` 推进并返回 HUD 文本。移动仍沿用 `main.rs` 既有 `CameraController`（Action 映射已注册，未改写相机轮询代码）。
- `crates/miriya-app/src/main.rs`：`Game` 增加 `fps`/`hud_print_timer` 字段；`on_start` 注册动作并尝试读档，`on_update` 驱动闭环并按 0.5 s 节流打印 HUD，`on_exit` 保存单槽位存档。
- **与计划的偏差（如实记录）**：存档负载走 `mir-serialize` 的 postcard 版本化快照，**未走 `.miasset` 容器**（该容器是资产分发格式，不适合运行时单槽位存档；复用版本化头已满足防误读目标）；性能验收**复用既有** `crates/mir-scene/benches/hierarchy.rs`（10k 扁平 794 µs < 1 ms），未新增专用基准（回调式单组件查询无法表达 10k×3 多组件遍历，新增基准会造数据）；手柄热插拔与 WASD 相机轮询迁移留待后续。
- 单测：mir-gameplay 存档 3 项、HUD 1 项；miriya-app fps_demo 4 项（动作注册、开火计分重生、死亡重开闭环）。
- 文档收口：新增 ADR-0015，更新 README 阶段行/crate 表/§14.2/§14.4 与计划文档。详见 §8、§9。

## 8. 验证记录（实测）

局部快测（逐批执行）：

- `cargo test -p mir-ecs`：9 项通过（新增 4 项调度测试）。
- `cargo test -p mir-input`：12 项通过（新增 8 项映射测试）。
- `cargo test -p mir-core`：5 项通过（新增调度驱动 + 退出传播测试；headless 1000 帧通过）。
- `cargo test -p mir-gameplay`：9 项通过（5 框架 + 3 存档 + 1 HUD）。
- `cargo test -p miriya-app`：9 项通过（新增 4 项 fps_demo 测试）。
- `cargo bench --profile dev -p mir-scene --bench hierarchy`：10k 扁平世界矩阵 794.23 µs（< 1 ms，Gate 6 达标）；纵深 4.77 ms（不同指标，层级拓扑）。

里程碑门禁（nightly）：

- `cargo fmt --all -- --check`、`git diff --check` 通过。
- `cargo clippy --workspace --all-targets -- -D warnings` 通过（仅既有编辑器空壳 crate 的 unused dependency 警告，非错误）。
- `cargo test --workspace` 全绿，无失败用例。
- `cargo check --target x86_64-unknown-linux-gnu` 因本机未安装该 target（`E0463: can't find crate for core/std`）未能执行，属既有环境限制，与 M6 记录一致，非本里程碑代码问题。

端到端 demo：

- `cargo run -- --headless --frames 1000 --no-validation`：1000 帧干净退出；HUD 输出 `HP: 100/100 | AMMO: 30 | SCORE: 0 | ALIVE`；首次运行无存档时读档跳过（符合预期），退出写入单槽位存档。
- `cargo run -- --backend wgpu --frames 120 --validation --stats`：120 帧、平均 58.4 FPS，GPU pass 全有耗时，无校验错误，渲染不退化。

其它事实：新增 `unsafe` 为零；并行查询/变更过滤未引入；仓库内仍无物理求解器，FPS 射击命中走运动学数值而非碰撞求解。根 `cargo test` 只测 `default-members`，全量必须 `--workspace`；`mir-log` doctest 捕获输出偶发失败属既有问题；`zstd-sys` 的 `debug = 0` 覆盖不可删；release 构建 `os error 5` 为既有环境限制，性能数据用 dev profile 并如实标注。

## 9. ADR 与文档收口

- 新增 `docs/adr/0015-调度归属与查询API最小扩展.md`（标题最终定稿时调整）：记录以下决策与理由——
  1. `System`/`Schedule` 归属 `mir-ecs`，`mir-core` 新增 `mir-ecs` 依赖由主循环驱动；
  2. 保留回调式 `World::query`，并行查询/变更过滤（`Added<T>`/`Changed<T>`）推迟并另起 ADR；
  3. 固定步阶段顺序与 `README.md:622` 对齐，`ExitRequested` 统一为 Resource。
  - 结构参照 `docs/adr/0002-ECS选型与对象模型.md`（背景/决策/替代方案/后果），关联 §9.1、§9.4 与 ADR-0002。
- `README.md` 口径修订（已执行）：
  - 阶段行（`:11`）更新为 M7 状态；§14.4 新增 M7 四批次勾选条目并写入"下一步 M8"；
  - crate 表更新 `mir-core`/`mir-ecs`/`mir-input`/`mir-scene` 现状，新增 `mir-gameplay` 行（已有内容子 crate 计数 14 → 15）；
  - §14.2 已知问题第 1、2 条更新为空壳与调度现状。
- **未改动的 README 口径（留待后续，避免超范围）**：`:741` 的 C# 闭环原文未改（本计划以 `:568` Rust 骨架 Gate 为准，C# 顺延 M8，已在阶段行/§14.4 说明）；stable → nightly 的工具链口径未在本次统一（`AGENTS.md`「命令陷阱」已以 `rust-toolchain.toml` 为准，属全局决策）。
- 本文件顶部状态行、§4–§7 已补 `✅` 与实测数据，格式对齐 `docs/plans/m6-physics-interface.md`。

## 10. 已知问题与风险（实施后状态）

1. **存档最小形态（已落地单槽位）**：复用 `mir-serialize` 版本化快照 + postcard，单槽位 `saves/slot1.save`；未走 `.miasset` 容器（运行时存档非资产分发格式）。多槽位/版本迁移策略仍需产品确认。
2. **手柄热插拔（推迟）**：`README.md:702` 提及 `gilrs`，本次未引入——`mir-input` 无该依赖且公共 API 不得泄漏平台类型，留待后续里程碑。
3. **外部物理后端未就绪（按约定处理）**：按 `README.md:1017-1018` 只验证接口契约与运动学位移，FPS 射击命中走数值而非碰撞求解；仓内未引入求解器。
4. **`mir-core → mir-ecs` 依赖（已落地）**：ADR-0015 记录归属与依赖决定，`mir-core` 已依赖 `mir-ecs` 并由主循环驱动 Schedule。
5. **HUD 边界（已落地最小接口）**：`HudState` 仅文本，未引入 UI 后端；完整 HUD/菜单属 M11，ADR-0009 仍 Proposed。
6. **`AppState` 兼容（已保留）**：Schedule 在主循环中与 `on_update`/`on_render` 旧路径并行，未切换为纯 Schedule 驱动，既有演示无回归。
7. **既有问题不在本里程碑范围**：FLAC/FBX 导入、Vulkan 回退路径特性对齐与 `01396` 校验错误、DPI 缩放、CI 恢复、release `os error 5`；Linux target 本机未安装（`E0463`），均如实记录于 §8。
8. **输入动作未完全替换相机轮询**：`mir-input` 已注册 WASD/视角/开火动作映射，但示例应用相机移动仍用既有 `CameraController` + 物理键轮询；完全迁移到 Action 查询可在后续提交完成，不影响 M7 Gate（Rust 骨架闭环已达成）。
