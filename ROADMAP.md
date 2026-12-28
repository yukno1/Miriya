# Miriya 路线图（ROADMAP）

> **定位**：本文件是路线图的**导航视图**，汇总当前状态、里程碑 Gate、垂直切片、风险与文档索引，便于快速定位。
> **单一真相源**：里程碑定义与 Gate 以 [`README.md` §8](README.md#8-里程碑与路线图) 为准；进度明细以 [`README.md` §14.4](README.md#144-下一步m2-剩余与后续里程碑) 为准；风险以 [`README.md` §12](README.md#12-风险与应对) 为准；架构决策以 [`docs/adr/`](docs/adr/) 为准；执行记录以 [`docs/plans/`](docs/plans/) 为准。本文件与上述来源冲突时，以上述来源为准并请同步修正本文件。
> **状态截至**：2026-12-14（`main` 分支，M7 已完成并通过代码审查）。

---

## 1. 当前状态速览

| 项 | 状态 |
|---|---|
| 当前里程碑 | **M7 游戏框架与输入 · 已完成**（批次 A–D 全落地） |
| 下一步 | **M8 C# 脚本运行时**（.NET 11 hostfxr 托管 + 版本化 C ABI + 绑定生成 + 热重载） |
| 当前垂直切片 | **v0.3 PBR Scene 已完成**；v0.4 Playable 待 M8/M9 收口 |
| 已完成 / 剩余 | M0–M7 ✅（净估算 58 人周） / M8–M13 ⬜（净估算 72 人周） |
| 发布平台 | Windows x64；Linux 仅保留 platform trait 与交叉 `cargo check` |
| 图形后端 | wgpu（默认优先） + Vulkan 1.3 / `vulkanalia`（回退或显式），共用公共 API |
| 物理 | 仅 `PhysicsBackend` 契约 + `NullPhysicsBackend`；**不实现求解器**，由外部后端提供 |
| 玩法语言 | C#（.NET 11）为唯一玩法脚本语言；不做蓝图/节点图/WASM |

M7 交付要点：ECS 分阶段 `Schedule`（固定步/100 ms 截断/统一退出资源）、输入 Action 映射与键位重绑 + TOML、游戏框架薄层、FPS 闭环 Rust 骨架 + HUD 文本接口 + 单槽位存档。C# 闭环顺延 M8 / v0.4。审查结论 `PASS`（无阻塞项），后续改进项见 §8。

---

## 2. 估算前提（README §8.1）

- 团队假设：**3–4 名 Rust 工程师（至少 1 名熟悉 .NET/C#）+ 1 名技术美术/QA**；外部物理后端与编辑器 UI 选型不计入估算。
- 人周为净开发估算，不含需求返工、内容制作与发布活动；排期按 **1.6×** 缓冲。
- 估算总计约 **130 人周**；含缓冲约 **208 人周** → 4 人团队约 **12–17 个月**，单人约 **3–4 年** 达到 v1.0。

---

## 3. 里程碑总表（M0–M13）

状态图例：✅ 已完成 · ⬜ 规划。Gate 与交付摘自 `README.md:560-575`，逐批执行记录见链接。

| ID | 里程碑 | 状态 | 人周 | 主要交付 | 退出标准（Gate） | 执行记录 |
|---|---|:---:|---:|---|---|---|
| M0 | 工程基线收敛 | ✅ | 2 | workspace 收敛、LICENSE、CI、rust-toolchain、ADR、`vulkanalia`/`.NET` spike | `cargo fmt/clippy/test --workspace` 全绿；Windows 测试 + Linux 编译检查 | README §14.4 |
| M1 | 平台与循环（Windows） | ✅ | 4 | winit 窗口/事件、Linux trait 占位、退出链路、输入快照、日志桥接、帧统计 | 开窗、按键/缩放、可退出、headless 1000 帧、Linux `cargo check` | README §14.4 |
| M2 | 渲染 v0（Vulkan） | ✅ | 12 | `vulkanalia` 实例/设备/交换链、Slang→SPIR-V、深度、相机、网格/实例、基础 PBR、RenderGraph、管线缓存 | v0.2「旋转立方体 + 自由相机」1080p 稳定；校验层无错误 | [m2-remaining.md](docs/plans/m2-remaining.md)、[v0.2-cube.md](docs/plans/v0.2-cube.md) |
| M3 | 场景与 ECS | ✅ | 8 | hecs 封装、Actor/Component、层级变换、序列化往返、场景加载/保存 | 10k 实体变换基准达标；关卡存取 golden 一致 | [m3-scene-ecs.md](docs/plans/m3-scene-ecs.md) |
| M4 | 资产管线 | ✅ | 10 | 异步加载、注册表、glTF/纹理/音频导入、依赖图、热重载、`.miasset` | 1 GB 场景不卡主线程；热重载 200 ms 内生效 | [m4-asset-pipeline.md](docs/plans/m4-asset-pipeline.md) |
| M5 | 材质与光照 | ✅ | 10 | Slang module、材质参数/纹理、IBL、CSM、SSAO、Bloom/色调映射 | v0.3「PBR 场景」1080p 60fps（中端独显） | [m5-material-lighting.md](docs/plans/m5-material-lighting.md) |
| M6 | 物理接口（不含实现） | ✅ | 6 | `PhysicsBackend` trait、世代句柄、固定步驱动、查询/事件/调试绘制、Null 后端、契约测试 | mock 后端通过契约测试；外部后端可按文档接入；仓库内无求解器 | [m6-physics-interface.md](docs/plans/m6-physics-interface.md)、[接入指南](docs/physics-backend-integration.md) |
| M7 | 游戏框架与输入 | ✅ | 6 | GameMode/Pawn/Controller、输入 Action 映射、HUD 接口、存档 | 可玩 FPS 闭环的 Rust 侧骨架（移动/射击/死亡/重开） | [m7-gameplay-input.md](docs/plans/m7-gameplay-input.md) |
| **M8** | **C# 脚本运行时** | ⬜ 下一步 | 8 | .NET 11 hostfxr 托管、版本化 C ABI、绑定生成、脚本生命周期、可卸载 ALC 热重载、C# 模板 | **用 C# 实现玩家移动/生成 Actor**；热重载 ≤ 1 s；无任何蓝图依赖 | 计划待编制 |
| M9 | 音频 | ⬜ | 6 | cpal 输出、混音器、解码、空间化、总线/效果 | 无爆音、设备切换稳定、offline 渲染测试 | 计划待编制 |
| M10 | 动画 | ⬜ | 12 | GPU 蒙皮、片段采样、混合树/状态机、根运动、IK 基础 | 50 角色 × 30 骨骼 60fps | 计划待编制 |
| M11 | 运行时 UI | ⬜ | 8 | 控件树、布局、输入路由、SDF 字体、UI pass、主题 | HUD/菜单/设置/暂停；UI ≤ 1 ms | 计划待编制 |
| M12 | 编辑器 | ⬜ | 28 | `mir-editor-core`（文档/命令/撤销/Inspector/视口/Gizmo/PIE）+ GPUI（`gpui-kit`）编辑器 UI + 视口合成 + C# 脚本构建 | 核心 headless 测试全绿；GPUI 编辑器可编辑/保存/PIE；视口由 vulkanalia 渲染 | 计划待编制；ADR-0009 |
| M13 | 打包与工具链（Windows） | ⬜ | 10 | `miriya new/run/build/cook/pack`、`.mipak`、自包含 .NET 运行时、shader 预编译 | v0.6「独立 exe + 资产包」；干净机器可运行；Linux 接口 check 通过 | 计划待编制 |

> 逐批明细、Gate 验证数据与已知偏差见各 `docs/plans/*.md`；M0–M6 的完成勾选见 `README.md:1221-1253`，M7 见 `README.md:1254-1257`。

---

## 4. 垂直切片（可演示版本）

摘自 `README.md:579-590`。每个里程碑以「一个能跑、能验收的 demo」结束，而非先造半成品子系统。

| 版本 | 演示内容 | 覆盖里程碑 | 状态 |
|---|---|---|:---:|
| v0.1 Hello GPU | 窗口 + 清屏 + 三角形 | M0–M2 | ✅ |
| v0.2 Cube | 透视相机、深度、网格、Transform、自由飞行 | M2 | ✅ |
| v0.3 PBR Scene | glTF 导入、IBL、CSM、色调映射 | M2–M5 | ✅ |
| v0.4 Playable | C# 脚本驱动的角色移动/跳跃/射击、物理（依赖外部后端）、HUD、音效 | M6–M9 | ⬜ 进行中（M6–M7 已就位，待 M8/M9） |
| v0.5 Editor Lite | 打开/保存关卡、拾取、Gizmo、Inspector、PIE、C# 脚本热重载 | M10–M12 | ⬜ |
| v0.6 Package | Cook + 打包 + 独立运行（Windows） | M13 | ⬜ |
| v1.0 Parity | 复刻第一/第三人称模板工作流、Windows + Vulkan、C# 玩法、文档齐全 | 全部 | ⬜ |

> v0.4 的角色移动/碰撞需要外部物理后端；后端未就绪时仅用 mock 验证接口契约，不把玩法行为计入验收（物理后端开发不属于 Miriya 工作量）。

---

## 5. 环 2 与环 3（v1.0 后重估）

摘自 `README.md:594-603`，均为粗估、时间待定。

| 编号 | 方向 | 依赖 | 粗估 |
|---|---|---|---|
| N1 | 网络复制（服务器权威、快照插值） | M7、固定步长 | 12–16 人周 |
| N2 | World Partition 简化版（关卡流式） | M3、M4 | 10–14 人周 |
| N3 | 高级渲染（SSGI/DDGI、虚拟几何研究） | M2、M5 | 研究型，20+ 人周 |
| N4 | 动画进阶（重定向、压缩、IK 完善） | M10 | 8–12 人周 |
| N5 | 富运行时 UI（数据绑定、复杂控件） | M11 | 10–14 人周 |
| N6 | 启用 Linux（复用已保留的平台接口） | M1、M13 | 8–12 人周 |

> 外部物理后端与编辑器 UI 框架不在 N 列：前者由用户自研（Miriya 只提供契约），后者在 M12 的 ADR-0009 定选型。

---

## 6. Definition of Done（所有里程碑通用）

摘自 `README.md:605-614`，每个里程碑验收必须满足：

- 单元/集成测试与文档齐全；`cargo test --workspace` 与 Clippy 全绿。
- 公共 API 通过 Rust 惯用法评审：所有权/借用、newtype、`enum`、`Result`；无 C++ 式继承/裸指针样板。
- C# 侧 `dotnet build/test` 通过；Vulkan 校验层在 debug/CI 无错误。
- 物理接口契约测试通过（mock 后端）；编辑器核心 headless 测试通过（不依赖 UI 框架）。
- 至少一个可运行 demo 或可复现命令；性能数据记入基准报告。
- 新增公共 API 有 rustdoc 示例；架构性变更有 ADR。
- 不引入已知崩溃/内存泄漏（`cargo miri` 或 sanitizer 抽查关键 crate）。
- 里程碑验收由至少一名非作者评审。

---

## 7. 关键约束与风险

### 7.1 不可逾越的架构边界

来源：[`AGENTS.md`](AGENTS.md)「必须遵守的边界」与 [`README.md` §9](README.md#9-子系统设计要点)。

1. **平台**：Windows x64 唯一发布实现；公共 API 不得出现 `HWND` 等平台专有类型。
2. **图形**：仅 wgpu 与 Vulkan 1.3 两套后端，禁止新增第三套原生后端或图形类型外泄。
3. **脚本**：玩法逻辑只用 C#；渲染/音频线程禁止调用托管代码。
4. **物理**：不实现物理求解器；外部后端经 `PhysicsPlugin` 注入。
5. **编辑器**：`mir-editor-core` 不得依赖 GPUI/winit/图形 API；编辑器 UI 统一采用 GPUI（`gpui-kit`），运行时与门面不得依赖编辑器。
6. **依赖方向**：底层不依赖上层；`mir-render` 通过帧数据而非 ECS/Scene 解耦。
7. **Rust 风格**：newtype/enum/trait/Result；库用 `thiserror`，CLI/应用用 `anyhow`；运行时不用 `panic!`/`unwrap` 做控制流。
8. **unsafe**：集中在 FFI/Vulkan/音频/平台边界并写 `// SAFETY:`；其他 crate `#![forbid(unsafe_code)]`。
9. **坐标与资产**：cm、Z-up、左手系；资产 UUID 引用、原生格式带版本头；缺失引用是构建错误。
10. **clean-room**：只参考 UE 公开文档与可观察行为，不用其商标命名产物。
11. **流程**：Conventional Commits；公共 API/crate 边界/资产格式/坐标约定改动先提 ADR/RFC；每个 PR 至少一名非作者评审。

### 7.2 重点风险与应对

摘自 `README.md:962-978`，按与后续里程碑的相关度排序；完整表见 [§12](README.md#12-风险与应对)。

| 风险 | 应对要点 | 关联里程碑 |
|---|---|---|
| C#/.NET 互操作、GC 与热重载 | 版本化 C ABI、生成绑定、句柄世代校验、边界测试；热重载失败回退 PIE | M8、M12 |
| 编辑器 UI（GPUI / `gpui-kit`）与事件循环/纹理共享 | `mir-editor-core` 零 UI 依赖；M12 实现离屏纹理/子表面适配；ADR-0009 记录许可证与 API 稳定性 | M12 |
| 编辑器工作量被低估 | 核心/UI 解耦、功能裁剪；先做搭关卡必需工具 | M12 |
| 范围失控（想对齐 UE 全部功能） | 同心环 + 里程碑 Gate；非目标写死；每个版本只做垂直切片 | 全程 |
| 外部物理后端的契约/集成/确定性 | trait 契约 + 可复用契约测试；`NullPhysicsBackend` 兜底 CI；坐标/生命周期/序列化文档化 | M6、v0.4 |
| 两后端驱动/适配器覆盖 | wgpu 默认覆盖更多适配器，Vulkan 1.3 回退；矩阵测试 + 校验层 + `spirv-val` + 设备丢失恢复 | M2 起持续 |
| Linux 接口长期不运行而锈化 | CI 交叉 `cargo check` + 平台 trait 契约测试；N6 前定期冒烟 | M13、N6 |
| 单人维护精力不足 | 按 3–4 人估算；单人模式缩小环 1 范围（先 v0.4） | 全程 |

### 7.3 环境限制（当前开发机）

- `rust-toolchain.toml` 为 **nightly**；README 部分段落写 stable，以文件为准。
- 本机未安装 `x86_64-unknown-linux-gnu` target，`cargo check --target ...` 报 E0463，属既有环境限制。
- release 构建曾因 build script 清理探测目录被拒（`os error 5`）失败；性能数据必要时用 dev profile 并标注。
- `zstd-sys` 的 `debug = 0` 覆盖用于规避本机 MSVC 18 的 `cl.exe` D8050，不可随意删除。
- 根 `cargo test` 只测 `default-members`，全仓库验证必须加 `--workspace`。

---

## 8. 下一步：M8 C# 脚本运行时

来自 `README.md:570`、[`ADR-0006`](docs/adr/0006-CSharp脚本运行时.md)、`README.md:1124`。当前 `mir-script` / `managed/Miriya.Runtime` / `managed/Miriya.Scripting` 仍为空壳，是 M8 的主要落点。

**范围**：.NET 11 hostfxr 托管、版本化 C ABI、绑定生成、脚本生命周期、可卸载 ALC 热重载、C# 模板。

**Gate**：用 C# 实现玩家移动/生成 Actor；热重载 ≤ 1 s；无任何蓝图依赖。

**开工前需落实**：

- 编制 `docs/plans/m8-csharp-runtime.md`（对齐 [M7 计划](docs/plans/m7-gameplay-input.md) 的批次/Gate/验证记录结构）。
- 将 `mir-gameplay` 的薄层接口暴露为版本化 C ABI；C# 侧规则取代 Rust demo 中的硬编码玩法（对应 [M7 计划](docs/plans/m7-gameplay-input.md) §9 未改的 `:741` C# 闭环标注）。
- 补齐 `global.json` 锁定的 SDK 11.0.100 与 `dotnet build/test` 门禁。

**M7 遗留改进项**（审查 `PASS`，非阻塞，可在 M8 前后收敛）：语义动作接入 FPS 闭环（替换原始键鼠轮询）、存档原子写与 headless 副作用隔离、`Schedule` 错误附系统名上下文、`possess` 校验 Pawn 句柄、动作名单源化、`mapping.rs` 职责拆分。明细见 [M7 计划](docs/plans/m7-gameplay-input.md) §7/§10。

---

## 9. 文档索引

**计划与执行记录**（`docs/plans/`）：[m2-remaining](docs/plans/m2-remaining.md) · [m3-scene-ecs](docs/plans/m3-scene-ecs.md) · [m4-asset-pipeline](docs/plans/m4-asset-pipeline.md) · [m5-material-lighting](docs/plans/m5-material-lighting.md) · [m6-physics-interface](docs/plans/m6-physics-interface.md) · [m7-gameplay-input](docs/plans/m7-gameplay-input.md) · [v0.2-cube](docs/plans/v0.2-cube.md)

**架构决策**（`docs/adr/`，0001–0016）：[0001 仓库布局](docs/adr/0001-仓库布局与workspace结构.md) · [0002 ECS 选型](docs/adr/0002-ECS选型与对象模型.md) · [0003 坐标系与单位](docs/adr/0003-坐标系与单位约定.md) · [0004 渲染管线与 RenderGraph](docs/adr/0004-渲染管线与RenderGraph.md) · [0005 Vulkan 单后端](docs/adr/0005-Vulkan单后端.md) · [0006 C# 运行时](docs/adr/0006-CSharp脚本运行时.md) · [0007 Windows-only](docs/adr/0007-Windows-only与Linux接口保留.md) · [0008 物理后端接口](docs/adr/0008-物理后端接口.md) · [0009 编辑器 UI 后端](docs/adr/0009-编辑器UI后端选型.md) · [0010 Rust-first 边界](docs/adr/0010-Rust-first与1-1迁移边界.md) · [0011 Slang](docs/adr/0011-着色器语言迁移到Slang.md) · [0012 帧数据与相机边界](docs/adr/0012-渲染帧数据与相机提交边界.md) · [0013 资产管线](docs/adr/0013-资产管线与原生容器.md) · [0014 wgpu 首选双后端](docs/adr/0014-wgpu首选双后端.md) · [0015 调度归属与查询 API](docs/adr/0015-调度归属与查询API最小扩展.md) · [0016 脚本 ABI 与版本策略](docs/adr/0016-script-abi与版本策略.md)

**RFC**（`docs/rfcs/`）：[0001 vulkanalia PoC](docs/rfcs/0001-vulkanalia-poc.md)

**其他**：[物理后端接入指南](docs/physics-backend-integration.md) · [仓库规范](AGENTS.md) · [主文档](README.md)
