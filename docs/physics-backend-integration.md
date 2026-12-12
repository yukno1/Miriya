# 外部物理后端接入指南（M6 / ADR-0008）

本文面向外部物理后端作者：如何在**不修改引擎、不引入求解器到仓库**的前提下，把自研后端接入 Miriya。
上游依据：`docs/adr/0008-物理后端接口.md`（物理仅接口）、`docs/adr/0003-坐标系与单位约定.md`（坐标/单位）。
可编译、可运行的完整示例在 `tests/physics_backend_example.rs`（`cargo test -p miriya-integration-tests --test physics_backend_example`）。

## 1. 边界与约定

- `mir-physics` 只定义契约与引擎侧胶水；宽相/窄相、约束求解、刚体动力学、角色控制器均由外部后端实现。
- 引擎坐标：**厘米、Z-up、左手系、X 前/Y 右**；固定步由 `PhysicsRuntime` 驱动，后端不自行累加时间。
- 常见物理引擎使用 Y-up 右手系时，在**后端自己的适配层**显式调用 `mir_physics::interop` 的转换函数；
  运行时不静默翻转坐标，业务代码不得手写轴交换（ADR-0003）。
- 后端不依赖窗口、渲染、ECS 或场景；`mir-scene` 可依赖 `mir-physics`，反向不允许。
- 确定性由后端自行声明（`is_deterministic`）并测试；引擎只保证固定步与调用顺序。

## 2. 实现 `PhysicsBackend`

实现 `mir_physics::PhysicsBackend`（`crates/mir-physics/src/backend.rs`）的全部方法：

| 类别 | 方法 | 约定 |
|---|---|---|
| 世界 | `create_world`、`destroy_world` | 重复创建/重复销毁报错；销毁后所有句柄失效 |
| 刚体 | `add_body`、`remove_body`、`set_body_transform`、`body_transform`、`set_body_velocity` | 返回世代 `BodyId`；陈旧句柄必须报错 |
| 碰撞体 | `add_collider`、`remove_collider` | 返回世代 `ColliderId`；删除刚体时其碰撞体一并失效 |
| 步进 | `step(FixedStep)`、`drain_contact_events` | `step` 只推进一步；事件取出后清空，不重复上报 |
| 查询 | `raycast`、`sweep`、`overlap` | 输入/输出均使用引擎坐标；距离单位为厘米，射线方向由调用方归一化 |
| 调试 | `debug_draw` | 只返回纯数据 `DebugShape`，不接触 GPU |
| 可选 | `export_state`、`import_state`、`is_deterministic` | 默认不支持状态导入、不声明确定性 |

错误统一用 `PhysicsError`（`WorldNotCreated`、`WorldAlreadyCreated`、`InvalidBody`、`InvalidCollider`、
`InvalidFixedStep`、`Unsupported`、`Backend(String)`）；类型定义见 `backend.rs`。

## 3. 通过 `PhysicsPlugin` 注入

后端 crate 实现 `PhysicsPlugin`，引擎侧调用 `PhysicsRuntime::use_plugin`（世界创建**之前**）：

```rust
use mir_math::Vec3;
use mir_physics::{
    FixedStep, NullPhysicsBackend, PhysicsBackend, PhysicsPlugin, PhysicsRuntime, RigidBodyDesc,
};

struct MyPlugin;

impl PhysicsPlugin for MyPlugin {
    fn name(&self) -> &'static str {
        "my-physics"
    }

    fn create_backend(&self) -> Box<dyn PhysicsBackend> {
        Box::new(NullPhysicsBackend::new()) // 换成外部后端实例
    }
}

let mut runtime = PhysicsRuntime::new(
    Box::new(NullPhysicsBackend::new()),
    FixedStep::from_hz(60.0),
);
runtime.use_plugin(&MyPlugin).expect("安装插件");
runtime.create_world(Vec3::new(0.0, 0.0, -980.0)).expect("创建世界");
let body = runtime.attach_body(42, RigidBodyDesc::default()).expect("挂载刚体");
runtime.advance(1.0 / 60.0).expect("推进固定步");
runtime.drain_contacts();
let _ = runtime.debug_shapes();
runtime.destroy_world().expect("销毁世界");
let _ = body;
```

`use_plugin` 内部调用 `create_backend()` 并替换当前后端；若世界已创建，返回
`PhysicsError::WorldAlreadyCreated`（`crates/mir-physics/src/runtime.rs` 的 `replace_backend`）。
世界销毁后可以再次替换后端。`EngineContext.physics` 默认安装 `NullPhysicsBackend`；
应用启动时按同样方式用 `use_plugin` 替换即可（`mir-core` / `miriya-engine` 无需改动）。

运行时负责固定步累加（dt 上限 100 ms、单帧最多 8 步）、`owner(u64) ↔ BodyId` 句柄表、
查询/事件/调试转发；外部后端只需实现契约。场景层通过 `Level::sync_physics` 把 `ActorId` 作为 owner 接入。

## 4. Y-up 右手的显式适配

`PhysicsBackend` 契约接收的是引擎坐标。若后端内部使用 Y-up 右手系，在适配层**逐项转换**并转换回去；
`tests/physics_backend_example.rs` 的 `YUpAdapterBackend` 是可运行的参考实现。

- 位置/方向：`interop::runtime_to_backend_vec3` / `backend_to_runtime_vec3`；方向另用 `*_direction` 保持归一化。
- 旋转：用 `interop::runtime_to_backend_quat` / `backend_to_runtime_quat`，不要手写轴交换。
- 变换：`runtime_to_backend_transform` / `backend_to_runtime_transform`；射线用 `runtime_to_backend_ray`。
- 速度、重力、碰撞体局部偏移、`ColliderShape::Box::half_extents` 按向量转换；
  半径、`half_height`、距离、颜色和时间是标量，原样传递。
- `RayHit`/`SweepHit` 的 `normal` 转回引擎方向，`distance` 不变；`BodyId`/`ColliderId` 原样透传。
- `DebugShape` 的位置/旋转按上述助手转回引擎坐标后再上报，渲染层无需感知后端约定。

映射公式为 `(x, y, z) -> (x, z, -y)` 及四元数共轭，细节与单测见 `crates/mir-physics/src/interop.rs`。
示例对 identity 四元数做保真（仍通过同一套 interop 助手），避免浮点乘法让 identity 变成 `0.9999999`
而触发契约自检的精确断言；实现时按需组合 `interop` 基础函数即可。

## 5. 自检与验证

后端作者在自己的测试中调用契约自检（位于 `mir_physics::contract`，不是独立 crate）：

```rust
use mir_physics::{assert_backend_contract, NullPhysicsBackend};

#[test]
fn my_backend_contract() {
    let mut backend = NullPhysicsBackend::new(); // 换成外部后端
    assert_backend_contract(&mut backend);
}
```

自检覆盖世界生命周期、句柄有效性与失效、变换读写、碰撞体增删、步进、三类查询、事件与调试数据；
不检查后端特有的数值行为，也不承诺物理确定性。

推荐验证命令：

```bash
cargo test --doc -p mir-physics
cargo test -p miriya-integration-tests --test physics_backend_example
cargo test -p miriya-integration-tests --test physics_contract
cargo check --target x86_64-unknown-linux-gnu   # 只验接口，不发布运行时
```

## 6. 边界提醒

- 示例性后端（含委托实现、mock、形状后端）只放在 `tests/` / `benches/`；**不要**把伪求解器写进 `crates/`。
- 本指南暂放 `docs/`；README §11.7 规划的 `docs/book/` 迁移不属于 M6 批次 D。
- M6 只定义 Gate 1–6；ADR-0008 决策 7 的“示例可运行”由本文 + `tests/physics_backend_example.rs` 闭环。
