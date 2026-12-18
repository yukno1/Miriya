# AGENTS.md

This file provides guidance to CodeBuddy Code and other AI coding assistants when working with code in this repository.

## 仓库定位

Miriya 是一个 clean-room 的 Rust 3D 游戏引擎，参照 Unreal Engine 的模块划分与工作流，但不做 1:1 移植。Windows x64 是当前唯一发布平台；C#（.NET 11）是唯一玩法脚本语言。进度以 `README.md` §14 为准，架构决策以 `docs/adr/` 为准；大量 `mir-*` crate 仍是空壳，动手前先确认目标子系统的现状。

## 常用命令

```bash
# 工具链与全仓库校验（以 rust-toolchain.toml 为准，当前为 nightly）
cargo check --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check --target x86_64-unknown-linux-gnu   # 只验证 Linux 接口，不发布运行时

# 示例应用：根目录 cargo run 默认进入 default-members = ["crates/miriya-app"]
cargo run
cargo run -- --frames 600 --width 1920 --height 1080
cargo run -- --headless --frames 1000 --no-validation
cargo run -- --validation --frames 120
cargo run -- --backend=wgpu --frames 120 --stats
cargo run -- --backend=vulkan --frames 120

# 单测 / 集成测试 / 基准
cargo test -p <crate> <test_name>
cargo test -p miriya-integration-tests
cargo test -p miriya-integration-tests asset_pipeline
cargo bench -p mir-scene --bench hierarchy
$env:MIRIYA_ASSET_BENCH_1GB='1'; cargo test -p miriya-integration-tests cold_load_poll_benchmark -- --ignored --nocapture

# 工具链
cargo run -p miriya-cli -- cook assets/fixtures --output assets/demo
cargo run -p mir-vulkan-probe
```

示例应用参数在 `crates/miriya-app/src/main.rs:768` 解析：`--headless`、`--frames[=N]`、`--width`、`--height`、`--validation` / `--no-validation`、`--stats`、`--graph-dump`、`--backend=wgpu|vulkan|auto`。

修改 `shaders/**/*.slang` 后必须用 `slangc ... -profile glsl_450 -target spirv -fvk-use-entrypoint-name -I shaders -o ...` 重新生成 `.spv`，并用 `spirv-val` 校验；完整逐文件命令见 `README.md` §14.3。

C# 侧由 `global.json` 锁定 SDK 11.0.100：`dotnet build` / `dotnet test` / `dotnet format` 用于 `managed/`。目前 `managed/`、`mir-script`、`mir-bindgen` 仍是骨架，没有实际 `.cs` 实现。

### 命令陷阱

- `README.md` 多处写 stable，但 `rust-toolchain.toml` 实际是 `nightly`；以文件为准。
- 根 `cargo test` 只测 `default-members`，全仓库验证必须加 `--workspace`。
- `cargo test --workspace` 中 `mir-log` doctest 在捕获输出模式下偶发失败，单独运行或加 `--show-output` 通过；属既有问题。
- 根 `Cargo.toml` 对 `zstd-sys` 的 `debug = 0` 覆盖是为规避本机 MSVC 18 的 `cl.exe` D8050，不要随意删除。
- 本环境 release 构建曾因 build script 清理 probe 目录被拒（`os error 5`）失败；GitHub Actions 已按用户决策取消，检查需在本地执行。

## 架构地图

Workspace 成员由根 `Cargo.toml` 定义为 `crates/*`、`tools/*` 和 `tests`；`tests/` 的包名是 `miriya-integration-tests`。`managed/` 不属于 Cargo workspace。

分层（`README.md` §5.1）：

```text
应用层   miriya-app · 游戏项目 · miriya-editor
门面     miriya-engine
工具层   miriya-cli · mir-build · mir-bindgen · mir-vulkan-probe
编辑器   mir-editor-core · mir-editor-ui · mir-editor-gpui（仅编辑器二进制）
运行时   mir-render · mir-scene · mir-physics（仅接口） · mir-animation · mir-audio · mir-ui · mir-gameplay · mir-script · mir-net
数据层   mir-asset · mir-serialize · mir-shader · mir-uasset
平台层   mir-window · mir-input · mir-platform
基础层   mir-core · mir-math · mir-log · mir-reflect · mir-tasks · mir-ecs · mir-object · mir-utils
```

关键入口与依赖：

- `crates/miriya-engine/src/lib.rs` 是门面，重导出既有子系统；`miriya-app` 只依赖门面。
- `crates/mir-render/src/backend.rs` 用 `enum ActiveBackend` 在 wgpu 与 Vulkan 之间静态分发；后端实现在 `src/wgpu/` 与 `src/vulkan/`。`mir-render` 不依赖 `mir-scene`，只消费 `Extract` 帧数据。
- `mir-asset` 负责 UUIDv7 `AssetId`、注册表/依赖图、rayon 异步加载、`.miasset` zstd 容器与热重载；`mir-build` 和 `miriya-cli` 在其上做 cook。
- `mir-scene` = ECS World + Actor 元数据/层级，世界矩阵按拓扑序烘焙进渲染帧数据。`Transform` 归 `mir-math`。
- `mir-editor-core` 只依赖 `mir-math` + `thiserror`，保持 UI 无关；编辑器 UI 统一采用 GPUI（`gpui-kit`），仅经 `miriya-editor` 的 `gpui` feature 链接。编辑器入口 `crates/miriya-editor/src/main.rs` 目前仍是占位。
- `mir-physics` 只有 `PhysicsBackend` 契约、世代句柄、固定步与 `NullPhysicsBackend`；仓库内没有求解器。
- `mir-script` / `managed/Miriya.Runtime` / `managed/Miriya.Scripting` 规划用 hostfxr 托管 C#，边界是版本化 C ABI + 不透明 64 位句柄；当前为空壳。

## 必须遵守的边界

1. **平台**：Windows x64 是唯一发布实现；公共 API 不得出现 `HWND` 等 Windows 专有类型。Linux 只保留 platform trait 占位并通过交叉 `cargo check` 防止接口腐烂；macOS/移动端/主机不做。
2. **图形**：只有 wgpu（默认优先）与 Vulkan 1.3 / `vulkanalia`（回退或显式）两套后端，共用同一公共 API。图形类型不得泄漏到 `mir-render` 之外；禁止新增 ash/DX12/OpenGL/Metal 或第三套原生后端。
3. **脚本**：玩法逻辑只用 C#；不做蓝图、节点图或 WASM 脚本。渲染线程与音频线程禁止调用托管代码。
4. **物理**：不实现物理引擎。不要在运行时 crate 或仓库内引入具体求解器；外部后端通过 `PhysicsPlugin` 注入。
5. **编辑器**：`mir-editor-core` 不得依赖 GPUI/winit/图形 API。编辑器 UI 统一采用 GPUI（`gpui-kit`），核心逻辑保持 UI 无关；运行时与门面不得依赖编辑器。
6. **依赖方向**：底层 crate 不依赖上层；子 crate 显式声明依赖，不得借门面 re-export 形成隐式耦合；`mir-render` 通过帧数据而非 ECS/Scene 解耦。
7. **Rust 风格**：用所有权/newtype/enum/trait/Result；不模拟 C++ 继承、虚表或 `UObject` 布局。库错误用 `thiserror`，CLI/应用用 `anyhow`；运行时与资产解析不用 `panic!` / `unwrap` 做控制流。
8. **unsafe**：集中在 FFI/Vulkan/音频/平台边界，每处写 `// SAFETY:`；其他 crate 使用 `#![forbid(unsafe_code)]`。禁止提交 `dbg!`、调试打印和死代码。
9. **坐标与资产**：运行时统一 cm、Z-up、左手系；坐标转换只在 `mir-math::interop` 与导入边界。资产用 UUID 引用，原生格式 `.miasset` / `.mimap` / `.mipak` 带版本头；缺失引用是构建错误。
10. **clean-room**：只参考 UE 公开文档与可观察行为，禁止复制或翻译 `../UnrealEngine` 源码，禁止使用 Unreal/UE 商标命名产物。
11. **流程**：Conventional Commits；PR 含测试、文档和性能基准（如涉及性能）。涉及公共 API、crate 边界、资产格式或坐标约定的改动先提 ADR/RFC；每个 PR 至少一名非作者评审。

## Agent 工作区约定

- Agent 专用 worktree 位于主仓库同级父目录 `../Miriya-agents`，固定在 `agents/work` 分支；启动 CodeBuddy、Claude Code 等 agent 时以其为 cwd，不切回主工作区改动。
- Agent 只提交到 `agents/work`（Conventional Commits）；不得直接提交或推送 `main`，不得自行删除或重建 worktree，改动留给用户评审后合入。
- 不设置 `CARGO_TARGET_DIR`，各 worktree 使用独立 `target/`；避免主工作区与 agent worktree 同时跑全量构建。
- 单个共享 worktree 供各 agent 串行使用；需要并行时按 `oil-plan` 为每个 agent 各开同级 worktree。
