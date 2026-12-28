# M8 任务清单（C# 脚本运行时：hostfxr → 版本化 C ABI → 绑定生成 → 生命周期/热重载 → C# 模板与验收）

- 日期：2026-12-26（计划编制）；2026-12-27（独立挑刺后修订；§6 范围取舍已按推荐 A 拍板）
- 状态：**实施中**（批次 0 ✅ 已完成；批次 1–6 待实施；实施时逐批补 `✅` 与实测数据）
- 上游依据：`README.md` §8.2（M8）/ §9.12 / §9.13 / §10.6 / §14.4；`ROADMAP.md` §8；`docs/adr/0006-CSharp脚本运行时.md`；`docs/plans/m7-gameplay-input.md`（格式与验收模板）。
- 约束：
  - **唯一玩法语言**：C#（.NET 11，`global.json` 锁定 SDK 11.0.100，`net11.0`）；**不做蓝图/节点图/WASM 脚本**。
  - **平台与边界**：Windows x64 唯一发布，Linux 只做 `cargo check --target x86_64-unknown-linux-gnu` 接口保留；公共 API 不泄漏 `HWND` 等平台类型；`mir-script` 平台无关。
  - **依赖方向（硬约束）**：`mir-core` 属基础层，**不得依赖 `mir-script`**；脚本宿主由 `miriya-app` 持有并驱动（见 §4.1）；底层不依赖上层，子 crate 显式依赖，不借门面形成隐式耦合；编辑器/UI 不进入运行时与门面。
  - **unsafe 边界**：FFI/hostfxr/`extern "C"` 集中在 `mir-script` 的 `ffi/` 模块，每处 `// SAFETY:`；其余新 crate 模块尽量 `#![forbid(unsafe_code)]`（新增 unsafe 仅限 FFI 层，需审计）；`mir-core`/`mir-gameplay`/`mir-scene`/`mir-input` 现有 `#![forbid(unsafe_code)]` 保持不变。
  - **脚本执行**：只在主线程 `update` 阶段调用托管代码；渲染/音频线程禁止调用托管代码；禁每实体 P/Invoke，热点留在 Rust；用户程序集为受信代码（非沙箱）。
  - **C ABI 契约**：表驱动函数指针 + 不透明 64 位世代句柄 + `SafeHandle` + UTF-8 显式所有权；跨边界只传句柄/ID 与长度约束视图，不持久化裸指针；托管异常在边界转错误码并附 C# 栈；版本不匹配启动即报错。
  - **序列化**：场景只保存 C# 类型名/稳定路径与参数，不序列化托管对象图；加载时由脚本重建实例。
  - **工具链**：Rust 侧验证以 `rust-toolchain.toml`（nightly）为准；C# 侧固定 SDK 11.0.100；GitHub Actions 已取消，门禁为本地命令清单 + 人工评审。
  - **命名与路径（已拍板）**：M8 阶段 CLI 包/二进名为 `miriya-cli`（`cargo run -p miriya-cli -- ...`）；README 中的 `miriya build/new` 作为发布期命令名，M8 以 `miriya-cli build/new` 实现并在文档记录差异；`miriya` 别名归 M13 打包阶段统一（见 §6 问题 4）。

## 1. 目标与 Gate

**M8 目标**：让 C# 成为唯一玩法脚本语言——.NET 11 运行时通过 `hostfxr` 进程内托管，Rust 与托管侧只经版本化 C ABI 通信；提供绑定生成、脚本生命周期、可卸载 `AssemblyLoadContext` 热重载与 C# 模板；由 C# 规则取代 Rust demo 的硬编码玩法。

**Gate（全部满足才算 M8 达成）**

1. **hostfxr 托管可用**：引擎进程内加载 .NET 11 runtime；最小 PoC 可调用托管入口并返回结果/错误；未安装 SDK 的开发机可报告明确诊断（非崩溃）。
2. **版本化 C ABI 可用**：表驱动函数指针 + 不透明 64 位句柄 + 世代校验；版本/布局不匹配在启动时返回明确错误；跨边界无持久裸指针；阶段 1 以 `mir-gameplay` 薄层（生成/销毁/占有/重生/计分/位移/输入路由/事件）为最小暴露面。
3. **绑定生成可用**：`mir-bindgen` 从单一 ABI 描述生成 `Miriya.Runtime` 的 C# `SafeHandle`/函数表声明与 Rust 侧表结构，生成物可复现、纳入构建校验（不手抄两份契约）。
4. **脚本生命周期可用**：C# 脚本实现 `OnStart/OnUpdate/OnStop`（或对应接口）按主线程 `update` 阶段执行；可注册 Actor 脚本与订阅输入语义动作；脚本启动/停止顺序与引擎一致；退出时先停脚本再销毁资源。
5. **C# 规则取代硬编码玩法（Gate 核心）**：验证场景 C# 脚本通过 ABI 驱动玩家 Pawn 位移（移动）、生成与销毁 Pawn（即游戏 Actor）、开火判定/命中/伤害/计分；`FpsDemo::hit_target` 与 `FpsDemo::update` 中的硬编码玩法规则（伤害 100、目标重置、分数+1、开火冷却 150 ms 等）迁移到托管侧；无任何蓝图/节点图依赖。
6. **可卸载 ALC 热重载**：监听脚本源/程序集变更 + 增量 `dotnet build`，在可卸载 `AssemblyLoadContext` 中换载；按稳定对象 ID 重新绑定；热重载 P95 ≤ 1 s（含构建与重新绑定）；失败时保留上一可运行程序集并报告错误（M8 只记录日志并回退 Rust demo；重启 PIE 的 UI 归 M12，§6 问题 3 已拍板）。
7. **C# 模板与构建入口**：`miriya-cli new script <dir>` 生成标准 `.csproj`（引用 `Miriya.Runtime` 项目/包）；`miriya-cli build` 调用 `dotnet build`（开发态）；模板开箱可被引擎加载并运行。
8. **工程门禁**：`cargo fmt --all -- --check`、`git diff --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；`dotnet build` 全绿、`dotnet format --verify-no-changes` 通过，`dotnet test` 在新增测试项目后全绿（离线包限制按 §10 风险 2 如实记录）；`cargo check --target x86_64-unknown-linux-gnu`（若本机安装 target）；headless 1000 帧与 wgpu 校验层 120 帧不退化；新增 unsafe 仅在 FFI 边界且每处 `// SAFETY:`。

**本期不做（明确边界）**

- 不做蓝图/节点图/可视化脚本系统；不做 WASM 脚本；不做 Lua/Python。
- 不做自包含 .NET 运行时打包与干净机器独立 exe（归 M13/v0.6）；M8 只验开发态（SDK 可调用 `dotnet` 环境）；`miriya-cli build` 在开发期调用 `dotnet build`，发布期 `dotnet publish` 分工记录在 §4.6，不实现打包。
- 不做 Native AOT（后续可选，且不支持热重载）；不做脚本沙箱/权限系统。
- 不做完整编辑器内 C# 编辑/调试 UI（M12）；不做多脚本语言、多程序集并行热重载的完整解决方案（只做单用户程序集 + 多类型稳定 ID 重绑）。
- 不做每实体 P/Invoke 或批量 `Span<T>` 数据通道全量实现——M8 先以每帧 1–2 次托管回调验证 Gate，批量通道只做设计约束与基准骨架（见 §10 风险 5）。
- 不顺手修 M7 遗留 HUD/手柄热插拔/输入相机轮询迁移（除 C# 规则所需的最小动作订阅与 Pawn 位移所需接口）。

## 2. 现状核对

| # | 事实 | 位置 | 对 M8 的影响 |
|---|---|---|---|
| 1 | `mir-script` 与 `mir-bindgen` 均为空壳（无依赖、无 bin） | `crates/mir-script/{Cargo.toml,src/lib.rs}`、`tools/mir-bindgen/{Cargo.toml,src/lib.rs}` | 从零落地；`mir-bindgen` 需新增 `[[bin]]` 才能 `cargo run -p mir-bindgen -- --check` |
| 2 | `managed/` 仅有 `Miriya.Runtime.csproj`（net11.0）与 `Miriya.Scripting.csproj`（引用 Runtime），无 `.cs`/`.sln`/测试工程 | `managed/Miriya.Runtime/Miriya.Runtime.csproj`、`managed/Miriya.Scripting/Miriya.Scripting.csproj`、`managed/` 目录清单 | 新增 `.sln`、生成绑定、脚本基类与测试工程均在 S-08；此前门禁只能直接构建两个 `.csproj` |
| 3 | `global.json` 锁 SDK 11.0.100（`rollForward: latestFeature`）；本机实测 SDK 11.0.100、运行时 `Microsoft.NETCore.App 11.0.0`、`dotnet format 11.0.100` 可用 | `global.json`、`dotnet --info` | C# 构建/格式化/运行可行；不依赖 CI |
| 4 | 本机 `hostfxr.dll` 位于 `C:\Program Files\dotnet\host\fxr\11.0.0\hostfxr.dll`；host pack `C:\Program Files\dotnet\packs\Microsoft.NETCore.App.Host.win-x64\11.0.0\runtimes\win-x64\native\` 提供 `nethost.dll`、`nethost.h`、`hostfxr.h`（头文件）与 `libnethost.lib`（静态库），**不含** `hostfxr.dll`；`nethost.dll` 的 `get_hostfxr_path` 为 `__stdcall`，`hostfxr.dll` 函数为 `__cdecl`（`hostfxr.h` / `nethost.h`）；`Cargo.lock` 有 `libloading 0.8.9`（vulkanalia 传递依赖），无 `netcorehost`/`hostfxr-sys` 缓存 | `C:\Program Files\dotnet\host\fxr\11.0.0\`、host pack native 目录、`hostfxr.h`、`nethost.h`、`Cargo.lock` | 批次 0 需明确用 `nethost.dll`（`__stdcall`）定位或直接定位 `hostfxr.dll`（`__cdecl`）；若 crates.io 不可用则用 `libloading` + 最小手写声明（§10 风险 1） |
| 5 | `README.md` §9.13 与 `docs/adr/0006-CSharp脚本运行时.md` 已定 C# 原则；**无** `docs/adr/` 记录 ABI 表布局/版本/错误码/脚本接口 | `README.md:745-761`、`docs/adr/0006-CSharp脚本运行时.md` | 批次 0 落 ADR-0016；ADR-0006 保持原则不动 |
| 6 | `GameplayWorld` 持有独立 ECS `World`，`Pawn` 仅含 id/health/max_health/life，无位移/Transform，**无 `despawn_pawn`**；`miriya-app::Level` 是另一个独立 `World`；`EngineContext.world` 是第三个 `World` | `crates/mir-gameplay/src/framework.rs`、`crates/mir-scene/src/scene.rs:35-45`、`crates/mir-core/src/lib.rs:55-75` | S-06 需补 Pawn 位移与 `despawn_pawn` 才能满足 Gate 5；不合并三个 World；由 Pawn 承载“生成 Actor”语义（§6 问题 1 已拍板方案 A） |
| 7 | `mir-core::tick` 顺序：`assets.poll → time.update → physics.advance → schedule.run → mapping.tick → app.on_update → app.on_render → stats.update → input.end_frame` | `crates/mir-core/src/lib.rs:144-193` | 方案 A 下脚本在 `miriya-app::Game::on_update` 驱动（此时 `mapping.tick` 已完成、读到当帧动作值），无需改 `mir-core` |
| 8 | `mir-core` 属基础层，**不得依赖** `mir-script`；当前 `miriya-engine` 未 re-export `mir-script` | `AGENTS.md` 分层图、`crates/mir-core/Cargo.toml`、`crates/miriya-engine/src/lib.rs` | 固定方案 A：`miriya-app` 持 `ScriptHost`；`miriya-engine` 仅 `pub use mir_script as script`（S-11 写集含 `crates/miriya-app/**` 与 `crates/miriya-engine/src/lib.rs`） |
| 9 | `Schedule` 支持 `SystemStage::{PreUpdate,FixedUpdate,Update,PostUpdate,Extract,Render,Shutdown}`，系统为 `FnMut(&mut World, f32)`；退出经 `ExitRequested` 资源统一 | `crates/mir-ecs/src/schedule.rs`、`crates/mir-ecs/src/system.rs` | 不把托管回调塞进 `Schedule`（`Schedule` 无法安全借到 `ScriptHost` 外部状态）；脚本调用点在 app 的 `on_update` |
| 10 | `mir-input` 已有 `InputMappingContext` 与内置动作常量 `MOVE/LOOK/FIRE/VERTICAL/BOOST/DAMAGE/RESPAWN` | `crates/mir-input/src/actions.rs`、`crates/mir-input/src/mapping.rs` | 脚本订阅输入暴露只读动作值快照；不让 C# 持有 `InputState` 裸指针 |
| 11 | `Game` 的移动/视角由 `camera_controller.update(...)` 执行，FPS 命中/伤害/冷却/计分在 `FpsDemo::update`/`hit_target` 硬编码 | `crates/miriya-app/src/main.rs:534-640`、`crates/miriya-app/src/fps_demo.rs` | S-13 把移动向量/开火冷却/命中伤害/计分规则交给 C#；Rust 负责把 C# 计算出的位移应用到 Pawn/相机并提交渲染 |
| 12 | `mir-asset` 已有 `notify` 监听 + 主线程 `poll()`，`reload_latency_ms()` 提供耗时埋点 | `crates/mir-asset/src/server.rs`、`hot_reload.rs` | 脚本热重载可独立监听脚本目录（复用 `notify` 依赖版本），不依赖 `mir-asset`；耗时记录采用同一口径 |
| 13 | `mir-physics` 有世代句柄先例（`slot:u32 + Generation(u32)`），无通用句柄表抽象 | `crates/mir-physics/src/handle.rs` | `mir-script` 实现统一 `HandleTable`（`u64` 编码 slot+generation），避免每类对象各写一套 |
| 14 | `miriya-cli` 仅 `cook` 子命令（clap），`mir-build` 仅 cook；无 `dotnet` 调用 | `tools/miriya-cli/src/main.rs`、`tools/mir-build/src/lib.rs` | S-15 增 `build` 与 `new script` 子命令；模板与 `Miriya.toml` 解析落 `mir-build` |
| 15 | `tests/` 是集成测试包，现有 5 个 test target（`scene_roundtrip`/`asset_pipeline`/`physics_*`） | `tests/Cargo.toml` | S-16 新增 `[[test]] script_runtime` 与 `script_hot_reload`（或合并）并登记 `tests/Cargo.toml`；未登记前直接 `--test` 会报错 |
| 16 | `mir-object` / `mir-reflect` 为空壳 | `crates/mir-object/src/lib.rs`、`crates/mir-reflect/src/lib.rs` | 绑定生成不依赖反射运行时：`mir-bindgen` 读 `abi.toml` 生成 C#/Rust 表；反射留后续 |
| 17 | `miriya-app` 入口 `main()` 在 `crates/miriya-app/src/main.rs:861`（`AGENTS.md` 写 768 已过期）；headless 1000 帧不建事件循环 | `crates/miriya-app/src/main.rs:861-940` | 计划以实际入口为准；headless 由 `AppState::on_start/on_update/on_exit` 驱动脚本 |
| 18 | 仓库无 `.github/`（Actions 已取消）；本机 NuGet 无用户缓存，离线源 `C:\Program Files (x86)\Microsoft SDKs\NuGetPackages` 含 MSTest 3.1.1（net6.0/netstandard2.0）与 Test SDK 17.10.0-preview | `AGENTS.md`、`dotnet nuget list source`、离线源目录 | 验收门禁本地执行；`dotnet test` 能否在 net11.0 离线运行需批次 2 实测（§10 风险 2） |
| 19 | `.gitignore` 已覆盖 `managed/**/bin/`、`managed/**/obj/`、`/saves/`；无 `templates` 构建产物或脚本临时构建目录规则 | `.gitignore` | S-13/S-16 新增的临时构建/模板输出目录需补忽略或使用系统临时目录并清理 |
## 3. 任务总表与并行拆分

**执行顺序**：批次 0（ADR/依赖/PoC）是唯一阻塞项；批次 1（ABI 契约+句柄表）与批次 2（绑定生成）串行（S-07 依赖 S-04）；批次 2 内部 S-07→S-08 串行。批次 3 依赖 1+2；批次 4 依赖 3；批次 5 依赖 4；批次 6 依赖 3+4+5（S-15 可与 S-16 并行）。

| 批次 | ID | 任务 | 依赖 | 允许修改/新建路径 | 估时 | 对应 Gate |
|---|---|---|---|---:|---|
| **0** | S-01 | 新增 `docs/adr/0016-script-abi与版本策略.md`：表布局、版本号/兼容规则、64 位句柄编码、错误码分段、字符串所有权、函数表演进规则、hostfxr/nethost 加载与卸载边界；更新 `README.md` 的 ADR 索引与脚本章节指向 | — | `docs/adr/0016-*.md`、`README.md`（仅脚本/ADR 索引与口径行）、`docs/plans/m8-csharp-runtime.md` | 0.5 d | 文档 |
| **0** | S-02 | 依赖评估与最小 hostfxr PoC：实测 `netcorehost` 可拉取性；否则用 `libloading`（已有 0.8.9）+ `nethost.dll`（`__stdcall`）或直接定位 `hostfxr.dll`（`__cdecl`）+ 最小 `hostfxr` 声明；验证 `hostfxr_initialize_for_runtime_config` → `get_delegate` → 调 C# 静态方法；记录返回码与 `Success_HostAlreadyInitialized` 语义；不得引入 ash/新图形依赖 | S-01 | `crates/mir-script/Cargo.toml`、`crates/mir-script/src/{lib.rs,ffi/**}`、`Cargo.lock`、`docs/plans/m8-csharp-runtime.md` | 1.5 d | Gate 1 |
| **0** | S-03 | 基线快照：记录当前全量门禁与 demo 输出（headless 1000、wgpu 120、Rust FPS HUD、两个 csproj 的 `dotnet build`），存入计划 §7；不创建 `.sln` | — | `docs/plans/m8-csharp-runtime.md` | 0.25 d | 回归基线 |
| **1** | S-04 | **ABI 单一来源**：新增 `crates/mir-script/abi/abi.toml` 定义 `abi_version`、结构体 size/align、函数表槽位与签名、错误码分段、句柄/字符串规则；`crates/mir-script/src/abi.rs` 读取/校验版本与常量；不手写第二份 C# 契约 | S-01 | `crates/mir-script/abi/**`、`crates/mir-script/src/abi.rs`、`crates/mir-script/src/lib.rs`、`crates/mir-script/Cargo.toml`、`Cargo.lock` | 1.5 d | Gate 2、3 |
| **1** | S-05 | `mir-script` 核心：`ScriptError`（thiserror，含错误码）、`HandleTable`（slot+generation、`u64` 编码、失效检测）、`ScriptValue`/守卫；全部纯 Rust + 单测；安全模块 `#![forbid(unsafe_code)]` | S-04 | `crates/mir-script/src/{error.rs,handle.rs,value.rs,lib.rs}` | 1 d | Gate 2 |
| **1** | S-06 | `mir-gameplay` 脚本前置契约：`Pawn` 增加位置（`position/set_position/translate`，默认 `spawn_point`）；`GameplayWorld` 增加 `despawn_pawn(pawn)`（并清理控制器占有关系/事件）；保留既有 API 语义；**不引入** `mir-script` 或 ABI 错误码（映射在 `mir-script` 侧完成，避免循环依赖） | S-05 | `crates/mir-gameplay/src/framework.rs`、`crates/mir-gameplay/src/lib.rs`、`crates/mir-gameplay/Cargo.toml` | 1 d | Gate 2、5 |
| **2** | S-07 | `mir-bindgen`：新增 `[[bin]] mir-bindgen`，读 `abi.toml` 生成（a）`managed/Miriya.Runtime/Bindings.cs`（函数表委托、SafeHandle、句柄封装、错误码枚举、UTF-8 视图 helper）；（b）`crates/mir-script/src/generated_abi.rs`（`#[repr(C)]` 表、版本校验、槽位索引）；带 golden 单测与 `--check` 模式 | S-04 | `tools/mir-bindgen/src/**`、`tools/mir-bindgen/Cargo.toml`、`Cargo.lock`、`managed/Miriya.Runtime/Bindings.cs`、`crates/mir-script/src/generated_abi.rs`、`crates/mir-script/src/lib.rs` | 2 d | Gate 3 |
| **2** | S-08 | `Miriya.Runtime`/`Miriya.Scripting` C# 基础：新增 `managed/Miriya.sln`；`Miriya.Runtime` 的 `ScriptEntry`/`ScriptBase` 抽象（`OnStart/OnUpdate/OnStop`）、函数表引用持有（`GCHandle`/显式释放）、`SafeHandle` 对象封装、错误码检查；新增 `managed/Miriya.Runtime.Tests`（优先使用本机离线 MSTest 3.1.1 资产，批次 2 实测） | S-07 | `managed/Miriya.Runtime/**`、`managed/Miriya.Scripting/**`、`managed/Miriya.Runtime.Tests/**`、`managed/Miriya.sln`、`.gitignore`（如需忽略测试输出） | 2 d | Gate 3、4 |
| **3** | S-09 | hostfxr 宿主生命周期：`ScriptHost`（解析 hostfxr/nethost 路径、初始化/版本检查、获取入口委托、调用、停止、卸载、错误传播 hostfxr 返回码/C# 异常栈）；`ScriptError` 映射；所有 unsafe 集中 `ffi/` 并逐处 `// SAFETY:`；`ScriptHost` 标记 `!Send + !Sync` | S-02,S-06 | `crates/mir-script/src/{host.rs,ffi/**}`、`crates/mir-script/Cargo.toml`、`Cargo.lock` | 2 d | Gate 1、4 |
| **3** | S-10 | 脚本调用面：输入动作快照（`InputMappingContext` 语义值）、`GameplayWorld` 事件队列、Pawn 生成/销毁/位移、开火/命中/计分接口；C# 托管侧调用链路打通（headless 可跑）；GameplayError→ABI 错误码映射放在 `mir-script` | S-09 | `crates/mir-script/src/**`、`managed/Miriya.Runtime/**`、`managed/Miriya.Scripting/**` | 1.5 d | Gate 4、5 前置 |
| **4** | S-11 | `miriya-app` 接入：`Game` 持 `ScriptHost`，在 `on_start` 加载（失败告警回退 Rust demo）、`on_update` 调用 `script.update(dt, &bridge, &input_snapshot)`（主线程）、`on_exit` 先 `stop` 再保存/释放；`miriya-engine` 仅 `pub use mir_script as script`；**不改 `mir-core`** | S-10 | `crates/miriya-app/src/{main.rs,fps_demo.rs}`、`crates/miriya-app/Cargo.toml`、`crates/miriya-engine/src/lib.rs`、`Cargo.lock` | 1 d | Gate 4、8 |
| **4** | S-12 | 可卸载 ALC 热重载：`ScriptLoadContext : AssemblyLoadContext(isCollectible: true)`；文件监听（脚本源变更，复用 `notify` 版本）+ 去抖 + 增量 `dotnet build`；**换载顺序：旧 ALC `OnStop` → 撤销旧绑定/停帧内调用 → 释放委托/句柄引用 → `Unload` → 创建新 ALC/实例 → 按稳定对象 ID 重绑 → `OnStart`**；构建/加载失败保留旧 ALC 继续运行；`reload_latency_ms` 与 P95 采样；跨 ALC 静态引用自查 | S-11 | `managed/Miriya.Scripting/**`、`crates/mir-script/src/{hot_reload.rs,ffi/**}`、`crates/mir-script/Cargo.toml`、`Cargo.lock`、`.gitignore` | 2.5 d | Gate 6 |
| **5** | S-13 | C# 模板与 FPS 规则迁移：`templates/script-basic/**`（标准 `.csproj` 引用 `Miriya.Runtime` + `OnStart/OnUpdate` 示例 + `Miriya.toml` 最小 `[scripting]`）；C# `FpsRules` 接管移动输入→Pawn 位移、开火冷却、命中/伤害/计分/目标重置；`miriya-app` 支持 `--script`（默认查找，失败回退并报告），保留无脚本 Rust 回退；Rust 仅执行通用流程与渲染 | S-08,S-12 | `templates/**`、`crates/miriya-app/src/{main.rs,fps_demo.rs}`、`managed/Miriya.Scripting/**`、`.gitignore` | 2.5 d | Gate 5、7 |
| **5** | S-14 | 场景/序列化边界：确认场景快照只存脚本类型名/稳定 ID/参数（不实现托管对象图序列化）；按已拍板方案 A（Pawn 即 Actor），只做 `miriya-app` 的 Pawn→演示 Actor/渲染实例映射，不在 `ActorSnapshot` 加字段；不实现场景 Level 方案 B | S-13 | `crates/miriya-app/src/**`（不改 `mir-scene` 快照） | 0.5–1 d | Gate 5 |
| **6** | S-15 | `mir-build`/`miriya-cli`：`build` 子命令（`dotnet build` 开发态，返回码/诊断透传）、`new script <dir>` 模板生成；读取 `Miriya.toml` `[scripting]`（程序集/入口类型/热重载开关）；缺失 SDK 给出可操作错误 | S-08,S-13 | `tools/mir-build/src/**`、`tools/mir-build/Cargo.toml`、`tools/miriya-cli/src/main.rs`、`tools/miriya-cli/Cargo.toml`、`templates/**`、`Cargo.lock` | 1 d | Gate 7 |
| **6** | S-16 | 集成测试与基准：`tests/script_runtime.rs`（ABI/句柄世代/版本不匹配/异常转换/安全边界 + 端到端 C# 移动/生成/销毁 Pawn/计分）与 `tests/script_hot_reload.rs`（或合并）；登记 `tests/Cargo.toml` 的 `[[test]]` 与 `mir-script` dev-dep；`crates/mir-script/benches/script_overhead.rs`（criterion 骨架，注册 `[[bench]]` 与 dev-dep；覆盖 `OnUpdate` 直调与热重载耗时）；测试用系统临时目录+唯一目录名，不写用户目录/不受 ALC GC 时序影响 | S-11,S-12,S-13 | `tests/**`、`tests/Cargo.toml`、`crates/mir-script/benches/**`、`crates/mir-script/Cargo.toml`、`Cargo.lock` | 2 d | Gate 6、8 |
| **6** | S-17 | 文档收口：更新 `README.md` §14.4/§14.2、`ROADMAP.md` §8/进度表、计划状态与实测记录；如需回写 ADR-0016；`AGENTS.md` 为代理约定文件，非必要不改，行号/命令偏差在计划与 README 记录 | S-16 | `README.md`、`ROADMAP.md`、`docs/adr/0016-*.md`、`docs/plans/m8-csharp-runtime.md` | 0.5 d | 文档 |

**并行/Worktree 拆分建议（oil-plan /fan-out-agents 兼容）**

- 串行主链：批次 0（S-01→S-02，S-03 可并行）→ 批次 1（S-04→S-05→S-06）→ 批次 2（S-07→S-08）→ 批次 3（S-09→S-10）→ 批次 4（S-11→S-12）→ 批次 5（S-13→S-14）→ 批次 6（S-15 与 S-16 可并行，随后 S-17）。
- 可并行窗口 1：S-02（hostfxr PoC）与 S-03（基线快照）互不依赖；写集不重叠（`mir-script` FFI PoC vs 仅计划 §7 记录）。若同 Worktree 串行跑，若要并行需为 S-02 单独 Worktree。
- 可并行窗口 2（不建议）：S-04 与 S-07 不并行（S-07 依赖 `abi.toml` 且都改 `Cargo.lock`）；S-07 完成后再启动 S-08。
- 可并行窗口 3：S-15（`tools/**` + `templates/**`）与 S-16（`tests/**` + `benches/**`）在 S-13 完成后可并行；两者都改 `Cargo.lock`，若并行需各自独立 Worktree、合并时按顺序解冲突并复跑局部快测。
- Worktree 隔离要求：每个 Worktree 不设 `CARGO_TARGET_DIR`；仅主链不并行执行全量构建；合并前逐个复跑对应局部快测。S-16 涉及 `dotnet build` 临时目录，用带 PID/UUID 的独立目录并清理。

## 4. 关键设计与取舍

### 4.1 架构与依赖方向（固定方案 A）

```
miriya-app（组合根：持有 ScriptHost，on_start/on_update/on_exit 驱动）
    ├─ miriya-engine（门面：pub use mir_script as script，仅导出）
    ├─ mir-script（hostfxr FFI + ABI 表 + 句柄表 + 生命周期/热重载驱动）
    │     ├─ mir-gameplay（Pawn/Controller/GameplayWorld 薄层 + 位移/despawn）
    │     ├─ mir-ecs / mir-input / mir-math / mir-log
    │     └─ libloading / hostfxr FFI（集中 ffi/ 模块）
    └─ mir-bindgen（工具）：读 abi.toml → 生成 C# Bindings.cs 与 Rust 表
managed/Miriya.Runtime（Runtime 封装 + 生成绑定）
managed/Miriya.Scripting（脚本基类/ALC 热重载/示例）
```

- **`mir-core` 不依赖 `mir-script`**：`mir-core` 是基础层（`AGENTS.md` 分层图、`README.md:274`），`mir-script` 是运行时层；不存在“把 `ScriptHost` 放进 `EngineContext`”的方案 B。`miriya-app` 作为组合根显式持有并驱动 `ScriptHost`；headless 由 `Engine::run_headless` 调用 `AppState` 的同一生命周期覆盖（`on_start/on_update/on_exit`），无需改 `mir-core`。
- `mir-script` **不依赖** `mir-render`/`mir-window`/`mir-asset`/编辑器 crate；平台相关只限 `ffi/` 加载 `hostfxr`/`nethost`，公共 API 不暴露平台类型。
- `mir-gameplay` 不依赖 `mir-script`（避免循环）；`GameplayError→ABI 错误码` 映射在 `mir-script` 的桥接层完成。`mir-script` 依赖 `mir-gameplay`/`mir-ecs`/`mir-input`/`mir-math`/`mir-log`。
- `miriya-engine` 门面新增 `pub use mir_script as script`（仅 re-export，不引入 `mir-core → mir-script` 依赖）；`miriya-app` 直接依赖 `miriya-engine`（门面）即可使用 `miriya_engine::script`。

### 4.2 ABI 与版本策略（需 ADR-0016 定稿）

- **单一来源**：`crates/mir-script/abi/abi.toml` 定义 `abi_version`、结构体 `size/align`、函数表槽位与签名（名称+索引，预留 `reserved`）、错误码区间（如 `1xxx` 参数/句柄，`2xxx` 状态/生命周期，`3xxx` 托管异常，`4xxx` 版本/加载，`9xxx` 未知）、句柄编码（`u64 = slot:32 | generation:32` 或带类型标签）、字符串/缓冲区视图规则。
- **函数表**：`ScriptApi` 为 `#[repr(C)]` 函数指针表，首字段 `abi_version: u32` + `size: u32`；C# 侧用 `[UnmanagedFunctionPointer(CallingConvention.Cdecl)]` 委托读取表中的函数指针。**函数表本身不是 OS handle**：Rust 在初始化时把 `ScriptApi` 表地址传给 C#，C# 用 `GCHandle`/`Marshal.GetFunctionPointerForDelegate` 固定回调委托并显式 `release`（由 Rust 结束后调用），不能把函数表地址塞进 `SafeHandle`。`SafeHandle` 只包裹用户可见对象句柄（`u64` 稳定 ID）。
- **句柄世代**：所有跨边界对象（Controller/Pawn/Actor/Entity/脚本实例）由 `mir-script` 的 `HandleTable` 分配 `u64`；Rust 维护 `slot→generation→value`；C# 侧不缓存裸值，只持 `SafeHandle`（内部 `ulong` ID）；每次调用先校验世代，失效返回 `HandleStale` 错误码；禁止把 Rust 指针/引用伪装成 `u64`。
- **字符串与缓冲区**：对象引用绝不以裸指针跨边界；UTF-8 数据以“长度约束视图（`ptr,len`）”跨边界，仅在**本次同步调用期间**由生产方拥有：Rust→C# 由 `mir-script` 分配/释放，C# 侧必须拷贝或当次消费、禁止存字段；C#→Rust 由 C# 用 `GCHandle`/固定缓冲在生产方内存中提供，Rust 在调用内消费；错误消息/栈同规则。长期状态一律经引擎句柄/复制 API 持有。
- **异常**：C# 入口 `try/catch` 后写入线程本地错误缓冲区（错误码 + UTF-8 消息 + 栈）；Rust 每次调用后读取并转 `ScriptError::ManagedException`；禁止受管异常跨越 `extern "C"`。
- **调用粒度**：Gate 验收采用“每帧 1–2 次托管入口（`OnUpdate` + 少量绑定调用）”的粗粒度模型；热路径（逐实体更新）留在 Rust。批量数组通道（`Span<T>`/native buffer）列为 M8 后优化。

### 4.3 脚本生命周期与主循环

- **宿主职责**：`mir-script::ScriptHost` 负责定位/加载 `hostfxr.dll`（可由 `nethost.dll` 的 `get_hostfxr_path` 或直接搜索 `dotnet\host\fxr`），初始化 runtime config（指向 `Miriya.Scripting.runtimeconfig.json`），获取入口委托，调用 `LoadAssembly`/`Start`，传 `ScriptApi` 表（`GCHandle` 固定回调委托），`OnUpdate(dt)`，`OnStop`/`Shutdown`，释放委托与关闭 context。
- **调用点（方案 A）**：`miriya-app` 持有 `ScriptHost`。`Game::on_start` 尝试加载（失败只告警并回退 Rust `FpsDemo`）；`Game::on_update` 在 `camera`/FPS 逻辑处调用 `script_host.update(dt, &bridge, &input_snapshot)`（此时 `mapping.tick` 已完成，读到当帧动作值），由 C# 计算移动/开火/伤害/计分，Rust 应用位移并提供事件；`Game::on_exit` 先 `script_host.stop()`，再保存存档/释放资源。`Engine::run_headless` 调用同一 `AppState` 生命周期，headless 自动覆盖。
- **生命周期顺序**：`ScriptHost::load`（版本检查）→ 构造脚本实例（稳定 ID 绑定）→ `OnStart` → 每帧 `OnUpdate(dt)` → 重载事件（见 §4.4）→ `OnStop` → 卸载 ALC → 释放委托/关闭 hostfxr context（进程退出时）。
- **失败策略**：初始化/加载失败 → `ScriptError` + 栈，回退无脚本模式（Rust demo）并在日志/`--stats` 报告；`OnUpdate` 异常 → 转错误码、记录 C# 栈、本帧跳过脚本（不 panic），连续失败阈值由 app 决定停用脚本并回退；热重载失败 → 保留旧 ALC/旧程序集，不中断 PIE，记录错误供重试。

### 4.4 热重载（≤ 1 s）

- **监听**：监听脚本项目/源文件目录（`notify`，复用 workspace 版本；隔离临时构建输出目录避免自触发）。事件去抖 100–200 ms，合并同一批变更。
- **构建**：调用 `dotnet build --no-restore`（若 `project.assets.json` 存在）或 `dotnet build`；输出到独立临时目录（带时间戳/唯一名），仅在构建成功后才换载。
- **换载顺序（先停旧、后载新）**：① 文件事件到达 → 去抖 → 增量构建；② 构建成功 → 向旧 ALC 发 `OnStop` → 停止帧内/定时调用旧实例 → 撤销旧绑定（句柄表保留稳定 ID，但旧委托/引用清空）→ 释放旧 `GCHandle`/委托；③ `AssemblyLoadContext.Unload()` 旧 ALC → 触发 GC（不阻塞主线程过久）；④ 创建新 collectible ALC，加载新程序集，实例化类型；⑤ 按**稳定对象 ID**（C# 类型名 + 实例 ID/PawnId）重建实例并重绑新句柄世代；⑥ 调用新 `OnStart`。顺序保证旧脚本不会在重绑后访问已失效的新句柄/已卸载对象。
- **耗时口径**：从文件变更事件到新脚本 `OnStart` 完成（含去抖 + 构建 + 旧停/新载 + 重绑）为热重载耗时；目标 P95 ≤ 1 s（本机 SSD + 增量构建）；用模板工程 5 次采样（预热一次 restore/build），记录 min/median/p95/max 与环境。
- **回退**：构建失败或加载失败时保持旧 ALC 与旧绑定继续运行；记录错误（含 C# 编译器诊断）；app 可提供“重载失败 → 重启 PIE”回退路径（本 M8 只记录日志，不实现编辑器 PIE UI）；重载后连续失败可在下一帧回退 Rust demo。

### 4.5 绑定生成与单一来源

- `abi.toml` 是唯一契约：`[abi] version = 1`、`[[types]]`、`[[functions]]`（槽位/名/参数/返回/错误码）、`[errors]`、字符串/句柄说明。
- `mir-bindgen` CLI/库（新增 `[[bin]]`）：`cargo run -p mir-bindgen -- generate --input crates/mir-script/abi/abi.toml --csharp out.cs --rust out.rs`；`cargo run -p mir-bindgen -- --check` 对生成物与仓库文件做字节比较，失败即非零退出；单测含 golden 与版本校验。
- 生成物：C# `Miriya.Runtime.Bindings`（函数表委托类型、`SafeHandle` 子类、错误码枚举、UTF-8 view helper）；Rust `generated_abi.rs`（`#[repr(C)]` 表、`ABI_VERSION`、函数表槽位索引）。
- 手写层（`mir-script` 的 `host.rs`、`HandleTable`、`Miriya.Runtime` 的 `ScriptHost` 封装）不得绕过生成表直接声明 C ABI 符号；审查用 `--check` 与 grep 兜底。

### 4.6 `miriya-cli`/`mir-build` 与模板

- 开发态（M8 验收）：`miriya-cli build` 调用 `dotnet build <project> -c Debug`（可 `--configuration` 覆盖）；返回码/诊断原样透传，非零退出即失败；不自动 `dotnet publish`。M8 阶段统一用 `miriya-cli`；`miriya` 别名归 M13（§6 问题 4 已拍板方案 A）。
- 发布态（M13）：`README.md:850` 的 `dotnet publish` 与自包含 .NET 运行时归 M13；本计划记录分工，不实现打包。
- `Miriya.toml` `[scripting]`：字段 `assembly`（相对路径，如 `bin/Debug/net11.0/Miriya.Scripting.dll`）、`entry_type`（入口类型全名）、`hot_reload`（bool）；缺失时脚本禁用并告警。解析落 `mir-build`（workspace 已有 `toml` 依赖，需在 `mir-build/Cargo.toml` 显式声明）。
- 模板：`templates/script-basic/**`（标准 `.csproj` 引用 `Miriya.Runtime`，含 `OnStart/OnUpdate` 示例与 `Miriya.toml` 最小配置）；`miriya-cli new script <dir>` 复制模板到目标目录（不写死开发机绝对路径；引用路径由模板占位/相对路径生成）；`bin/`/`obj/`/临时脚本构建目录纳入 `.gitignore` 或清理。

### 4.7 场景与“生成/销毁 Actor”的边界（重要取舍）

- 当前 `GameplayWorld`（`mir-gameplay`）与 `Level`（`mir-scene`）各持独立 `mir-ecs::World`；M8 **不合并**三者 World（那会动 M3/M7 架构与既有代码，超出范围）。
- M8 的“生成/销毁 Actor”验收口径（§6 问题 1 已拍板方案 A）：
  - **解释 A（推荐）**：在 `mir-gameplay` 语义中生成/销毁 Pawn 即为“生成/销毁 Actor”（Pawn 是游戏实体）；C# 经由 ABI 调用 `spawn_pawn`/`despawn_pawn` 并设置 Pawn 位置实现移动；`miriya-app` 把 Pawn 映射到演示 Actor/渲染实例（可选视觉呈现）。S-06 已把 `Pawn` 位置与 `despawn_pawn` 列为前置契约。
  - **解释 B**：必须在 `mir-scene::Level` 中真正 `spawn_actor`/`despawn_actor`，需 `mir-script` 暴露 `Level` 句柄/桥接，`miriya-app` 把 `Game` 的 `Level` 接入脚本宿主；工作量更大且触及场景层级/渲染提交/序列化，需额外约 1–1.5 d 与 ADR/RFC。
- 场景序列化：若 A，不先在 `ActorSnapshot` 加字段（M8 不以场景保存为 Gate）；若 B，需在 `mir-scene` 增加脚本类型名/参数的稳定序列化字段并升级快照版本（ADR/RFC）。
## 5. 分层验证标准

### 5.1 执行器局部快测（每批完成即跑，不跑全量）

| 批次 | 局部快测命令（在本机实测的形态） | 预期 |
|---|---|---|
| 0 | `cargo test -p mir-script`；`cargo run -p mir-script --example hostfxr_poc`（或等价单测） | hostfxr/nethost 路径解析、入口调用单测通过；缺 .NET 环境时显式 skip 并说明 |
| 1 | `cargo test -p mir-script`（按测试名过滤单次一个 filter）；`cargo test -p mir-gameplay` | 句柄世代/ABI 版本/Pawn 位移与 despawn 单测通过；既有 gameplay 测试不回归 |
| 2 | `cargo test -p mir-bindgen`；`cargo run -p mir-bindgen -- --check`；`dotnet build managed/Miriya.sln`；`dotnet test managed/Miriya.sln`（若离线包可行） | 生成物 golden 一致；C# 工程可构建/测试 |
| 3 | `cargo test -p mir-script`；`cargo test -p miriya-integration-tests --test script_runtime`（先在 S-16 或本批登记 target） | 加载/调用/异常转错误码通过 |
| 4 | `cargo test -p mir-script --lib`；`cargo test -p miriya-app`；`cargo test -p miriya-integration-tests --test script_hot_reload`（登记后） | 生命周期成对、主线程调用、热重载换载与失败保旧通过 |
| 5 | `cargo test -p miriya-app`；`cargo test -p miriya-integration-tests --test script_runtime`；`cargo run -- --headless --frames 1000 --no-validation` | C# 规则驱动 Pawn 位移/生成/销毁与得分；无脚本回退不回归；headless 1000 帧通过 |
| 6 | `cargo test -p mir-build`；`cargo test -p miriya-integration-tests --test script_hot_reload`；`cargo run -p miriya-cli -- build --help`；`cargo build -p mir-script --benches` | 构建/模板/热重载 P95 ≤ 1 s 记录；bench 可编译 |

> 命令口径修正：`cargo test` 每个 filter 只能接一个（不能 `handle abi`）；`cargo build` 不支持 `--check`；`mir-bindgen` 的 `--check` 是自有二进制参数。`mir-bindgen` 需在 S-07 增加 `[[bin]]`。`--test script_runtime` 需先登记 `tests/Cargo.toml`（S-16，或 S-11 先登记空壳 target 再在 S-16 填内容）。

### 5.2 合并前全量门禁（唯一次数在批次 6 收尾/合并前；S-08 之前用两个 csproj 替代 .sln）

```bash
cargo fmt --all -- --check
git diff --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
dotnet build managed/Miriya.Runtime/Miriya.Runtime.csproj
dotnet build managed/Miriya.Scripting/Miriya.Scripting.csproj
# S-08 新建 managed/Miriya.sln 之后替换为：
dotnet build managed/Miriya.sln
dotnet format managed/Miriya.sln --verify-no-changes
dotnet test managed/Miriya.sln
cargo build -p mir-script --benches
cargo run -- --headless --frames 1000 --no-validation
cargo run -- --backend wgpu --frames 120 --validation --stats
```

- 若本机已安装 Linux target：追加 `cargo check --target x86_64-unknown-linux-gnu`；未安装则如实记录（与 M6/M7 一致，不视为失败）。
- `mir-log` doctest 捕获输出偶发失败：单独 `cargo test -p mir-log --doc -- --show-output` 复核并按既有问题记录。
- release/profile 构建本机受 `os error 5` 限制时，只用 dev profile 基准并标注（不得把 dev 数据写成 release 数据）。
- `dotnet test` 离线口径：本机无用户 NuGet 缓存，离线源含 MSTest 3.1.1（net6.0/netstandard2.0）与 Test SDK 17.10.0-preview。批次 2 实测 `dotnet test managed/Miriya.sln`；若因目标框架/缺失依赖失败，改为 `dotnet build` + `dotnet format --verify-no-changes` 硬门禁，并在计划/README 明确记录“dotnet test 未能在本机离线运行”及原因（不得声称通过）；在具备包缓存/网络时补跑。

### 5.3 关键过程不变量与指标

- **主线程约束**：脚本入口只在 `Game::on_update`（`Engine::tick` 内）调用；`ScriptHost` 类型为 `!Send + !Sync`（编译期断言或 `PhantomData<Rc<()>>`）；`debug_assert!`/测试验证渲染/资产线程不调用托管代码。
- **分层不变量**：`mir-core`/`mir-gameplay`/`mir-scene`/`mir-input` 无新增依赖指向 `mir-script`；`mir-script` 无依赖指向 `mir-render`/`mir-window`/`mir-asset`/编辑器；审查用依赖图/grep 核对。
- **版本不匹配**：人为修改 `abi.toml` 版本/函数表长度后启动 `ScriptHost`，必须返回版本错误且不调用任何托管代码（测试覆盖）。
- **句柄失效**：销毁 Pawn/Controller 后对旧 `u64` 句柄调用（C# `SafeHandle` 已释放或 Rust 校验）返回 `HandleStale` 而非崩溃/别名（测试覆盖）。
- **异常隔离**：C# `OnUpdate` 中 `throw` → Rust 收到错误码+调用栈字符串；进程不中断、后续帧仍可运行（测试覆盖）。
- **热重载**：修改模板脚本常量（如移动速度）→ 观测到 `reload_latency_ms` 与 P95 ≤ 1 s；构建失败（注入语法错误）→ 旧脚本继续生效、错误日志含 C# 编译诊断；恢复后再次重载成功；旧 ALC 在 `Unload` 后不再被回调（弱引用/GC 验证，容忍时序）。
- **资源/泄漏**：重复热重载 10 次后 ALC 卸载计数与句柄表无增长（容忍 GC 时序）；`GCHandle`/委托释放无泄漏。
- **测量方法**：热重载 P95 至少 5 次采样（增量构建，预热一次 restore/build），记录 min/median/p95/最大值与环境（CPU/磁盘/OS build）；性能基准放 `crates/mir-script/benches/` 的 dev profile。

## 6. 已拍板的范围取舍（2026-12-27 用户确认）

> 架构边界已按硬约束固定：`mir-core` 不依赖 `mir-script`，`miriya-app` 持 `ScriptHost`（§4.1 固定方案 A）。以下为产品/范围取舍，均已按推荐 A 拍板，实施时不得再留 B 分支。

1. **“生成/销毁 Actor”的验收口径（已拍板 A）**：`GameplayWorld::spawn_pawn`/`despawn_pawn`（Pawn 即游戏 Actor）+ 位移/事件/渲染映射即为 Gate 的“生成/销毁 Actor”；不合并 `GameplayWorld` 与 `Level` 的 ECS World（S-06 含 Pawn 位置与 `despawn_pawn` 前置）。不做 `mir-scene::Level` 的 `spawn_actor`/`despawn_actor` 桥接，不改 `ActorSnapshot`。
2. **`miriya-cli build` 开发/发布分工（已拍板 A）**：M8 只做开发态 `dotnet build`；`dotnet publish`/自包含运行时/免 SDK 运行归 M13；README 口径统一为“开发 build / 发布 publish”。
3. **失败回退策略（已拍板 A）**：M8 不实现编辑器 PIE 重启 UI；构建/加载失败保留旧程序集并日志告警，脚本初始化失败时 demo 回退 Rust `FpsDemo`（保留无 .NET 环境可运行）。不新增 `--require-script` 硬失败开关。
4. **CLI 二进制命名（已拍板 A）**：M8 统一用 `miriya-cli build/new`，不新增 `[[bin]] miriya`；`miriya` 别名归 M13 打包阶段统一。
5. **hostfxr FFI 依赖（已拍板 A→B 顺序，实测确定）**：批次 0 先实测能否拉取 `netcorehost`/`hostfxr-sys`；若 crates.io 不可用（当前本环境 `cargo search` SSL 失败），采用后备 B——`libloading`（已有 0.8.9）+ `nethost.dll`（`__stdcall` `get_hostfxr_path`）或直接搜索 `C:\Program Files\dotnet\host\fxr\*\hostfxr.dll`（`__cdecl` 函数）+ 最小手写 `hostfxr` 声明，集中 `ffi/`，声明来源写入 ADR-0016（本机 SDK host pack 头文件 `hostfxr.h`/`nethost.h`）。最终采用哪种由批次 0 实测结果决定并在 §8.1 记录。

## 7. 当前基线快照（批次 0 执行 S-03 后填入实测）

**状态：✅ 已执行（2026-12-28）**。以下均为开工前在工作区实测（不凭历史摘要）：

| 项 | 命令 | 结果 | 日期 |
|---|---|---|---|
| Rust 静态/格式 | `cargo fmt --all -- --check`、`git diff --check` | 通过（均 exit 0） | 2026-12-28 |
| Clippy | `cargo clippy --workspace --all-targets -- -D warnings` | 通过（exit 0，47.58s） | 2026-12-28 |
| 全量测试 | `cargo test --workspace --no-fail-fast` | 通过（exit 0；84 个 test suite 汇总 295 passed / 0 failed / 4 ignored，含批次 0 新增 2 个单元测试与 3 个集成测试） | 2026-12-28 |
| C# 现状 | `dotnet build managed/Miriya.Runtime/Miriya.Runtime.csproj`、`dotnet build managed/Miriya.Scripting/Miriya.Scripting.csproj` | 通过（空骨架 0 warning / 0 error，exit 0） | 2026-12-28 |
| C# 格式 | `dotnet format managed/Miriya.Runtime/Miriya.Runtime.csproj --verify-no-changes`、`dotnet format managed/Miriya.Scripting/Miriya.Scripting.csproj --verify-no-changes` | 通过（exit 0） | 2026-12-28 |
| headless | `cargo run -- --headless --frames 1000 --no-validation` | 通过（exit 0；Actor 数 13，1000 帧，HUD `HP: 100/100 / AMMO: 30 / SCORE: 0 / ALIVE`） | 2026-12-28 |
| wgpu 校验层 | `cargo run -- --backend wgpu --frames 120 --validation --stats` | 通过（exit 0；NVIDIA GeForce RTX 3060 Laptop GPU，backend Vulkan，0 校验错误） | 2026-12-28 |
| Vulkan 校验层 | `cargo run -- --backend=vulkan --frames 120` | 通过（exit 0；校验层已启用；Intel Iris Xe Graphics；IBL 回退告警属既有行为，ADR-0014） | 2026-12-28 |
| Linux 接口 | `cargo check --target x86_64-unknown-linux-gnu` | 未执行（E0463：本机未安装 `x86_64-unknown-linux-gnu` target） | 2026-12-28 |

> 注：历史摘要报告 2026-12-24 稳定化收尾时全量门禁已通过；批次 0 仍须在开工前重跑一次基线以满足本计划“事实核实”要求，避免环境漂移。基线阶段没有 `managed/Miriya.sln`，不得写 `.sln` 命令。

## 8. 验证记录（实施时逐批填写）

> 本表为**待填模板**：批次 0–6 执行时按批次追加实测输出，不得预填。每批至少记录改动文件、核心处理点、命令与退出码、通过/失败数、未验证项、偏差；未实际执行的命令明确写“未执行（原因）”。

### 8.1 批次 0（S-01/S-02/S-03：ADR、hostfxr PoC、基线）

- **状态**：✅ 已完成（2026-12-28）。
- 改动文件：`docs/adr/0016-script-abi与版本策略.md`（新增，Accepted）；`crates/mir-script/Cargo.toml`、`crates/mir-script/src/lib.rs`、`crates/mir-script/src/ffi/{mod.rs,hostfxr.rs,nethost.rs}`；`crates/mir-script/tests/hostfxr_poc.rs`；`crates/mir-script/examples/hostfxr_poc.rs` 与 `examples/hostfxr_poc/fixture/{Poc.csproj,Program.cs}`；`Cargo.lock`；`README.md`（§9.13 实现契约链接）；`ROADMAP.md`（ADR 索引 0001–0016）；本计划 §7 / §8.1。
- 核心处理点：ADR-0016 定稿 `abi.toml` 字段口径、函数握手（`abi_version`/`size`/`reserved`）、`u64 = slot:32 | generation:32` 句柄编码、错误码分段（1xxx/2xxx/3xxx/4xxx/9xxx）、UTF-8 所有权、函数表演进与弃用、`nethost`/`hostfxr` 加载与多上下文返回码。PoC 落地：`ffi/nethost.rs` 用 `libloading` 动态加载 SDK host pack `nethost.dll` 调用 `__stdcall` `get_hostfxr_path`，失败回退扫描 `DOTNET_ROOT`/`PATH`/默认目录；`ffi/hostfxr.rs` 用 `netcorehost 0.23.0`（`latest` 覆盖 `net11_0`，不启用网络下载特性）加载 `hostfxr.dll`、初始化 runtime、调用默认签名 `int Entry(IntPtr,int32)`，并以原始符号探测状态码；`unsafe` 仅限 `ffi/`，其余保持 `deny(unsafe_code)` + `deny(unsafe_op_in_unsafe_fn)`。
- 命令与结果：
  - `cargo test -p mir-script`：通过（exit 0；单元测试 2 passed：x86 根目录识别、64 位进程过滤 x86 候选；集成测试 3 passed：定位/加载/状态码描述）。
  - `cargo run -p mir-script --example hostfxr_poc`：通过（exit 0）；实测输出：`hostfxr=C:\Program Files\dotnet\host\fxr\11.0.0\hostfxr.dll`、`via_nethost=true`、`dotnet_root=C:\Program Files\dotnet`；`init #1: is_primary=true status=Primary raw=0 (Success)`；`call_entry result: 42`；缺失入口返回 `EntryPointFailed`（不崩溃）；`context closed（runtime 仍在进程内）`；`probe same config: 1 (Success_HostAlreadyInitialized)`；`probe different config: 2 (Success_DifferentRuntimeProperties)`；`probe invalid config: -2147450733 (InvalidConfigFile)`。**实测发现**：首个 primary context 仍存活时同一线程再次初始化会阻塞，故设计为单 runtime、单长期 context，二次初始化只在关闭后用于探测/兼容校验。
  - 基线全部门禁（§5.2 前半）：见 §7（fmt/git diff/clippy/全量测试/C# build+format/headless/wgpu 校验层/Vulkan 均通过；Linux target 未安装，记 E0463）。
  - `cargo clippy -p mir-script --all-targets -- -D warnings`、`cargo fmt -p mir-script -- --check`：通过（exit 0）。
- 未验证项：一般 Linux 运行（仅保留接口；本机无 `x86_64-unknown-linux-gnu` target）；无 .NET 环境的跳过路径仅由单测分支覆盖，未在真实无 .NET 机器验证。
- 偏差：计划允许“`netcorehost` 可拉取时直接用”；实测 `netcorehost 0.23.0` 可用且 `latest` 覆盖 `net11_0`，但为避免构建期 NuGet 下载，采用 `netcorehost`（无 `nethost-download`）+ `libloading` 动态加载本机 `nethost.dll` 的组合，不直接声明 `hostfxr-sys`；`nethost` 路径回退与 `hostfxr` 原始符号探测实现了计划要求的返回码记录。回退扫描按进程位宽过滤 x86 根目录与 `win-x86` host pack，避免同版本时误选 x86 `hostfxr.dll`（实测 `os error 193` 根因）。

### 8.2 批次 1（S-04/S-05/S-06：ABI 单一来源、core、gameplay 前置）

- **状态**：⬜ 待执行。
- 改动文件：`crates/mir-script/abi/**`、`crates/mir-script/src/{abi.rs,error.rs,handle.rs,value.rs,lib.rs}`、`crates/mir-gameplay/src/{framework.rs,lib.rs}`。
- 核心处理点：`abi.toml` 单一来源与 Rust 校验；`HandleTable`（`slot:32 + generation:32`）与失效检测；`Pawn` 位置（`position/set_position/translate`）与 `despawn_pawn`；`GameplayError→ABI 错误码` 映射只在 `mir-script` 维护。
- 命令与结果：
  - `cargo test -p mir-script`：
  - `cargo test -p mir-gameplay`：
- 未验证项：
- 偏差：

### 8.3 批次 2（S-07/S-08：绑定生成与 C# 基础）

- **状态**：⬜ 待执行。
- 改动文件：`tools/mir-bindgen/{src/**,Cargo.toml}`、`managed/Miriya.Runtime/{Bindings.cs,*.cs,*.csproj}`、`managed/Miriya.Scripting/**`、`managed/Miriya.Runtime.Tests/**`、`managed/Miriya.sln`。
- 核心处理点：`mir-bindgen` 新增 `[[bin]]`；生成 C# 函数表/FN pointer 委托、`SafeHandle` 与错误码枚举；生成 Rust `generated_abi.rs`；`ScriptBase`/`ScriptEntry`、`GCHandle`/委托显式释放；离线 `dotnet test` 实测结果如实记录。
- 命令与结果：
  - `cargo test -p mir-bindgen`：
  - `cargo run -p mir-bindgen -- --check`：
  - `dotnet build managed/Miriya.sln`：
  - `dotnet test managed/Miriya.sln`（若离线包不可用则填“未执行（原因）”）：
  - `dotnet format managed/Miriya.sln --verify-no-changes`：
- 未验证项：
- 偏差：

### 8.4 批次 3（S-09/S-10：hostfxr 宿主与脚本调用面）

- **状态**：⬜ 待执行。
- 改动文件：`crates/mir-script/src/{host.rs,ffi/**}`、`crates/mir-script/src/**`、`managed/Miriya.Runtime/**`、`managed/Miriya.Scripting/**`。
- 核心处理点：`ScriptHost` 生命周期、`!Send + !Sync`、入口委托获取、异常转错误码与栈、输入动作快照/Pawn 生成销毁位移/开火命中计分桥接；所有 `unsafe` 集中 `ffi/` 并逐处 `// SAFETY:`。
- 命令与结果：
  - `cargo test -p mir-script`：
  - `cargo test -p miriya-integration-tests --test script_runtime`：
- 未验证项：
- 偏差：

### 8.5 批次 4（S-11/S-12：app 接入与可卸载 ALC 热重载）

- **状态**：⬜ 待执行。
- 改动文件：`crates/miriya-app/src/{main.rs,fps_demo.rs}`、`crates/miriya-app/Cargo.toml`、`crates/miriya-engine/src/lib.rs`、`managed/Miriya.Scripting/**`、`crates/mir-script/src/{hot_reload.rs,ffi/**}`、`.gitignore`。
- 核心处理点：`Game` 持 `ScriptHost`（`on_start/on_update/on_exit`）；失败回退 Rust demo；旧 ALC `OnStop`→停调用→释放委托/句柄→`Unload`→新 ALC→按稳定 ID 重绑→`OnStart`；失败保留旧程序集；`reload_latency_ms` 采样。
- 命令与结果：
  - `cargo test -p miriya-app`：
  - `cargo test -p mir-script --lib`：
  - `cargo test -p miriya-integration-tests --test script_hot_reload`（登记后）：
- 热重载采样（≥5 次，记录环境）：min / median / P95 / max 待填。
- 未验证项：
- 偏差：

### 8.6 批次 5（S-13/S-14：C# 模板与 FPS 规则迁移）

- **状态**：⬜ 待执行。
- 改动文件：`templates/script-basic/**`、`crates/miriya-app/src/{main.rs,fps_demo.rs}`、`managed/Miriya.Scripting/**`、`crates/miriya-app/src/**`。
- 核心处理点：模板 `.csproj` 引用 `Miriya.Runtime` + `OnStart/OnUpdate` 示例 + `Miriya.toml`；C# `FpsRules` 接管移动/开火冷却/命中/伤害/计分/目标重置；`--script` 默认查找与失败回退；Pawn→演示渲染实例映射；不先改 `ActorSnapshot`（方案 A）。
- 命令与结果：
  - `cargo test -p miriya-app`：
  - `cargo test -p miriya-integration-tests --test script_runtime`：
  - `cargo run -- --headless --frames 1000 --no-validation`：
- 未验证项：
- 偏差：

### 8.7 批次 6（S-15/S-16/S-17：CLI、集成测试/基准、文档收口）

- **状态**：⬜ 待执行。
- 改动文件：`tools/mir-build/{src/**,Cargo.toml}`、`tools/miriya-cli/{src/main.rs,Cargo.toml}`、`templates/**`、`tests/{script_runtime.rs,script_hot_reload.rs,Cargo.toml}`、`crates/mir-script/benches/**`、`README.md`、`ROADMAP.md`。
- 核心处理点：`miriya-cli build` 透传 `dotnet build` 诊断；`new script <dir>` 模板生成；`tests/Cargo.toml` 登记 `[[test]]`；bench 注册 `[[bench]]`；文档口径收口。
- 命令与结果：
  - `cargo test -p mir-build`：
  - `cargo test --workspace --no-fail-fast`：
  - `cargo clippy --workspace --all-targets -- -D warnings`：
  - 全量门禁（§5.2）逐条退出码与结果：
- 未验证项：
- 偏差：

### 8.8 里程碑收口（批次 6 后统一填写）

- 新增 `unsafe` 数量与位置：待填（仅允许 `mir-script/src/ffi/**`，逐处 `// SAFETY:`）。
- 分层依赖复核（`mir-core`/`mir-gameplay`/`mir-scene`/`mir-input` 不依赖 `mir-script`）：待填。
- 实际耗时 vs 估算（批次 0–6）：待填。
- README §14.4 勾选与 `ROADMAP.md` §8 状态：待填。
- 本计划顶部状态：待填（达成后改“已完成”并把 §1 Gate 1–8 逐条标 `✅`/实测证据）。
## 9. ADR 与文档收口

### 9.1 新增 ADR-0016（批次 0，S-01）

- 文件：`docs/adr/0016-script-abi与版本策略.md`；结构参照 `docs/adr/0006-CSharp脚本运行时.md`（背景/决策/替代方案/后果）与 `docs/adr/0015-调度归属与查询API最小扩展.md`（决策编号化）。
- 定位：ADR-0006 保留“C# 是唯一玩法语言、hostfxr 托管、版本化 C ABI、异常隔离、序列化、线程约束、发布形态”等原则；ADR-0016 只记录 M8 需要定稿的**实现契约**：
  1. **单一来源**：`crates/mir-script/abi/abi.toml` 为唯一契约，`mir-bindgen` 生成 C# `Bindings.cs` 与 Rust `generated_abi.rs`，禁止手写第二份；`--check` 纳入门禁。
  2. **版本握手**：`ScriptApi` 首字段 `abi_version: u32` + `size: u32`；主版本不同直接拒绝启动，同主版本按 `size` 向后兼容（新增槽位只能追加，`reserved` 预留），启动握手失败不得进入任何托管入口。
  3. **句柄编码**：`u64 = slot:32 | generation:32`（必要时保留高位类型标签的演进位，M8 先不启用）；C# `SafeHandle` 只包对象句柄不包函数表；失效返回 `HandleStale`；禁止裸指针伪装为 `u64`。
  4. **错误码分段**：`1xxx` 参数/句柄，`2xxx` 状态/生命周期，`3xxx` 托管异常，`4xxx` 版本/加载，`9xxx` 未知；Rust 侧 `ScriptError`（`thiserror`）与 C# 侧枚举由生成器同源产出。
  5. **字符串/缓冲区所有权**：UTF-8 长度约束视图只在当次同步调用内有效；Rust→C# 由 `mir-script` 拥有并在调用后释放，C# 必须当次拷贝/消费；C#→Rust 由 C# 固定内存在调用内提供；持久状态走句柄或复制 API。
  6. **FFI 边界**：`nethost.dll` 的 `get_hostfxr_path` 为 `__stdcall`、`hostfxr.dll` 函数为 `__cdecl`；`hostfxr.dll` 位于 `dotnet\host\fxr\<版本>\`，host pack 只含 `nethost.dll` 与头文件；`hostfxr_initialize_for_runtime_config` 可能返回 `Success` / `Success_HostAlreadyInitialized` / `Success_DifferentRuntimeProperties`，不得假设 runtime 只能初始化一次；若引入 `netcorehost`/`hostfxr-sys` 受限于离线环境，允许 `libloading` + 最小声明，声明来源写进 ADR。
  7. **ALC 与卸载顺序**：全部用户程序集在 collectible ALC；先 `OnStop`→停调用→释放委托/句柄引用→`Unload`→GC→新建 ALC→按稳定 ID 重绑→`OnStart`；构建/加载失败保留旧 ALC。
  8. **依赖方向与场景边界**：`mir-core` 不依赖 `mir-script`，宿主由 `miriya-app` 持有；`mir-script` 不依赖渲染/窗口/资产/编辑器；M8 的“生成/销毁 Actor”在 `GameplayWorld` 的 Pawn 语义上验收（§6 已拍板，不做场景 Level 方案 B）。
- 状态：M8 开工时 **Proposed**，随批次 0 PoC 实测定稿为 **Accepted**（§6 的范围取舍已由用户 2026-12-27 拍板，不再作为定稿前置）；变更同步更新 `ROADMAP.md` §9 文档索引的 ADR 列表（0001–0016）与 `README.md` ADR 引用口径。

### 9.2 `README.md` 口径修订（S-01 小改，S-17 收口）

- 阶段行（`:11`）：M8 开工/完成时更新当前阶段文字；完成后写入 C# 运行时闭环、模板、热重载实测结论。
- §9.13：补“实现落点”链接（ADR-0016、计划文件），不重写原则；`hostfxr` 依赖口径以实际落地为准。
- §10.6：明确“M8 开发态 `miriya-cli build` 调 `dotnet build`；`dotnet publish` 与自包含运行时归 M13”，消除原文与 M8 范围冲突（§6 问题 2 已拍板 A，M8 不实现 publish）。
- §14.4：新增 M8 批次条目（0–6）与勾选；完成后追加“下一步 M9 音频”。
- §14.2：已知问题按 §10 实际状态更新（`dotnet test` 离线可用性、FFI 依赖、热重载环境限制、M7 遗留项是否顺带收敛）。
- `README.md` 顶部“最新变更”按仓库惯例写 M8 一行摘要；不修改历史 ADR 记录。
- ADR 索引：`README.md` 若有 ADR 列表/引用处补 0016；`ROADMAP.md` §9 的“0001–0015”改为“0001–0016”并追加 0016 链接。

### 9.3 `ROADMAP.md` 修订（S-17）

- 顶部“下一步/当前垂直切片/已完成-剩余”：M8 进度变化时同步；不提前把 M8 标 ✅。
- §8（下一步：M8）：完成后改为“已完成/交付要点”，保留范围、Gate、开工前需落实项，补实测结论（热重载 P95、C# 驱动验证、`dotnet test` 口径），并写明 §6 已拍板的 5 项选择。
- M8 表项“计划待编制”改为计划链接 `docs/plans/m8-csharp-runtime.md`；`M9` 行“计划待编制”在 M8 完成后仍保持，直到 M9 计划生成。
- “M7 遗留改进项”逐条标注哪些在 M8 收敛、哪些仍遗留，不静默删除。

### 9.4 本计划状态维护

- 批次执行时把对应段 `状态` 从 `⬜ 待执行` 改为 `✅`（或 `⚠️ 部分完成（原因）`），并在 §8 填真实命令与结果；不改历史记录。
- 完成后把顶部“计划待实施”改为“已完成（日期，审查结论）”，并按 `docs/plans/m7-gameplay-input.md` 的格式补 Gate 证据与后续项。
- `AGENTS.md` 为代理约定文件：M8 只把已核实的事实偏差（如 `miriya-app` 入口行号、`README.md` 命令名与 M8 阶段 CLI 名差异）记录在本计划 §2/§10 与 README，是否更新 `AGENTS.md` 由用户决定，不纳入 S-17 写集。

## 10. 已知风险与未决项（实施前预判，执行后回填）

1. **FFI 依赖离线不可得（中）**：`cargo search` 在本环境因 crates.io SSL（`SEC_E_NO_CREDENTIALS`）不可用，`Cargo.lock` 无 `netcorehost`/`hostfxr-sys`。应对：批次 0 先实测 `cargo fetch`；不可得则采用 `libloading 0.8.9` + `nethost.dll`（`__stdcall`）或直接搜索 `hostfxr.dll`（`__cdecl`）路径 + 最小手写声明，集中 `ffi/`，声明来源写入 ADR-0016。风险不阻塞 Gate 1，但需在审查中单独确认 FFI 安全性。
2. **C# 测试框架离线可用性（中）**：本机无用户 NuGet 缓存，离线源 MSTest 3.1.1（net6.0/netstandard2.0）与 Test SDK 17.10.0-preview 能否在 `net11.0` 下还原/运行未实测。应对：批次 2 先小步实测；失败则测试工程改为零外部依赖的控制台测试/自建断言（或只保留 `dotnet build` + `dotnet format` 门禁），并在计划/README 注明“未使用 MSTest/未运行 `dotnet test`”的真实状态，不得用“预计通过”替代记录。
3. **跨 ECS World 语义（高）**：`GameplayWorld`、`miriya-app::Level`、`EngineContext.world` 是三个独立 `World`；§6 已拍板方案 A（Pawn 即 Actor 语义），不实现场景 Level 方案 B；风险收敛为实施中仍可能有人误改 `Level`/`ActorSnapshot`。应对：守住 S-06 的 Pawn 位置/`despawn_pawn` 前置契约；审查 S-14 写集只含 `crates/miriya-app/src/**`，若确需改 `mir-scene` 必须另起 ADR/RFC 并回报用户。
4. **热重载 ≤ 1 s 受磁盘/增量构建影响（中）**：`dotnet build` 增量、去抖、ALC 卸载/GC 时序都可能使单次超 1 s；本机为开发机而非发布机。应对：固定模板工程、预热一次 restore/build、采样 ≥5 次并记录环境；把“文件变更→新 `OnStart` 完成”作为口径；若 P95 超标，先记录实测与瓶颈（去抖/构建/GC），不得伪造数据，必要时由用户放宽口径或拆分构建/换载指标。
5. **批量数据通道未做（中）**：Gate 要求每帧 1–2 次托管入口；若验证场景需要逐 Pawn/组件更新，M8 不做 `Span<T>`/native buffer 批量通道会暴露性能瓶颈。应对：M8 只在设计约束与基准骨架中预留；批量通道另起 ADR/RFC（后续里程碑），性能敏感路径保持 Rust。
6. **ALC 卸载与 GC 非确定（中）**：`AssemblyLoadContext.Unload()` 与 GC 回收不保证即时；弱引用/卸载计数测试可能偶发超时。应对：测试以“最终可回收”为断言并用重试/宽限；避免托管侧持有静态引用跨 ALC；运行时日志打印卸载计数；不接受把未卸载 ALC 当作通过。
7. **hostfxr 多上下文兼容（中）**：`hostfxr_initialize_for_runtime_config` 的 `Success_HostAlreadyInitialized` / `Success_DifferentRuntimeProperties` 行为需在 .NET 11 实测；同进程多次初始化/退出可能受 runtime 单例限制。应对：批次 0 PoC 显式记录返回码；`ScriptHost` 按“进程内单 runtime、一次初始化并复用”设计，退出路径只关 context 不粗暴卸载 runtime；测试覆盖重复创建/销毁。
8. **Vulkan 校验层环境（低）**：本机 Vulkan 校验层/驱动可用性需批次 0 实测；`--backend=vulkan` 可能无校验层或出现既有环境问题。应对：与 M6/M7 一致如实记录环境限制，不以失败臆测代码缺陷；wgpu 120 帧校验层仍是硬门禁。
9. **既有工程门禁口径差异（低）**：本机无 `.github/` Actions；Linux target 可能未安装（`E0463`）；`mir-log` doctest 捕获输出偶发失败；release 构建受 `os error 5` 限制。应对：按 §5.2 逐条如实记录“通过/未执行（原因）”，release 性能改用 dev profile 并标注；不借 M8 顺手修既有环境问题。
10. **依赖边界回退风险（中）**：实现中容易把 `ScriptHost` 塞进 `EngineContext`/`mir-core` 或让 `mir-gameplay` 依赖 `mir-script`。应对：S-11 只改 `miriya-app` 与 `miriya-engine` 的 re-export；错误码映射留在 `mir-script`；§5.3 分层不变量在审查时用依赖图/grep 核对，并有单测/审查清单。
11. **脚本主线程约束被破坏（低）**：异步资产回调/渲染线程误调托管代码会破坏运行时假设。应对：`ScriptHost` 强制 `!Send + !Sync`，调用只能从 `Game::on_update` 进入；测试/调试断言线程 ID；审查所有 `ScriptHost` 调用点。
12. **模板路径与 `.gitignore`（低）**：模板复制到用户目录后，`bin/`/`obj/` 与临时构建目录可能污染工作区或被误提交。应对：S-13/S-16 使用带 PID/唯一名的系统临时目录并在测试结束清理；模板自身含 `.gitignore`（或补根 `.gitignore` 规则）；不写死 `E:\Workspace\...` 绝对路径。

## 11. 后续衔接

- **M9 音频**：按 `README.md` §9.10 推进 `mir-audio`（cpal 输出、混音、解码、空间化、总线）；M8 不实现音频，不为脚本增加音频 FFI（音频线程禁止调用托管代码的约束延续）。M9 计划另起 `docs/plans/m9-audio.md`，并引用本计划 §4.2/ADR-0016 的线程边界。
- **批量通道与性能**：M8 的基准骨架与单次调用开销数据作为输入；若后续需要逐实体脚本更新，另起 ADR/RFC 定义 `Span<T>`/native buffer 批量通道与所有权规则，不直接扩展函数表槽位（按 ADR-0016 的演进规则）。
- **`miriya` 别名与发布态**：`miriya` 命令名、`dotnet publish` 与自包含 .NET 11 运行时归 M13（§6 问题 2/4 已拍板 A）；M8 不提前实现，M13 直接接管。
- **编辑器 PIE 热重载 UI**：M12 接入 `ScriptHost` 的构建/加载/重载接口（`mir-editor-core` 保持 UI 无关）；本计划只提供 headless 可用的宿主与日志。
- **M7 遗留改进项**：语义动作完全替换相机轮询、存档原子写与 headless 副作用隔离、`Schedule` 错误附系统名、`possess` 校验、动作名单源化、`mapping.rs` 拆分——M8 只处理 C# Gate 所需的最小部分，其余在后续稳定化提交或 M9 前收敛。

---

## 附：本计划“本期不做”快速核对

- 不做蓝图/节点图/可视化脚本；不做 WASM/Lua/Python。
- 不做 `dotnet publish`/自包含 .NET 运行时/干净机器独立 exe（归 M13；§6 已拍板 A）。
- 不做 Native AOT；不做脚本沙箱/权限系统。
- 不做编辑器内 C# 编辑/调试 UI（归 M12）；不做多程序集并行热重载完整方案。
- 不做每实体 P/Invoke 或全量 `Span<T>` 批量通道（只留设计约束与基准骨架）。
- 不合并 `GameplayWorld`/`Level`/`EngineContext.world`；不做场景 Level 方案 B；不改 `mir-core` 依赖方向。
- 不顺手修 M7 遗留 HUD/手柄热插拔/相机轮询迁移（除 C# Gate 所需最小接口）。
- 不新增图形后端、不引入物理求解器、不复制 UE 源码或商标命名。
