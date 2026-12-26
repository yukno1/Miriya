# 全仓库代码审查修复方案

- 日期：2026-12-16
- 状态：**已实施（2026-12-24 稳定化收尾）**；F1–F8/S1–S6 修复已落地至 `agents/work`，第 4 节 PR 拆分中仅保留文档/ADR 待后续补齐项
- 来源：`oil-code-review` / `oil-explore` 全仓库现状审查（`agents/work` 与 `main` 同为 `c96ca63`，无 diff）
- 目标：按优先级消除阻塞项，补齐回归测试与文档一致性；不改动既有架构边界
- 约束：
  - 仅 Windows x64 发布；渲染仅保留 wgpu（默认优先）与 Vulkan 1.3 / `vulkanalia` 两套后端。
  - 不引入物理求解器、DX12/OpenGL/Metal/ash 或蓝图/WASM 脚本方案。
  - 运行时与资产解析路径不得用 `panic!` / `unwrap` 做控制流；FFI/Vulkan/平台边界的 `unsafe` 必须带 `// SAFETY:`。
  - 涉及公共 API、crate 边界、资产格式或坐标约定的改动，实施前补 ADR/RFC 并走评审；本文不替代 ADR。
  - 本文档只描述方案，不包含代码补丁。

## 1. 修复范围与总体验收

### 1.1 阻塞项（Must Fix）

| ID | 问题 | 优先级 | 主要位置 |
|---|---|---|---|
| F1 | wgpu 11-11-10 HDR 格式错误映射为 `Rgb10a2Unorm` | P0 | `crates/mir-render/src/wgpu/resources.rs:77` |
| F2 | wgpu surface `Outdated` / `Lost` / `Suboptimal` 无可靠恢复路径 | P0 | `crates/mir-render/src/wgpu/render.rs:70`、`crates/mir-render/src/wgpu/surface.rs:73` |
| F3 | 窗口先于 surface/backend 销毁，违反 raw-window-handle 生命周期约束 | P0 | `crates/mir-window/src/lib.rs:147`、`crates/mir-core/src/lib.rs:209`、`crates/mir-render/src/wgpu/init.rs:175`、`crates/mir-render/src/vulkan/mod.rs:186` |
| F4 | `.miasset` 容器头未校验即按 `uncompressed_len` 预分配 | P0 | `crates/mir-asset/src/container.rs:107` |
| F5 | HDR RLE 前置未压缩长度检查误拒绝合法压缩数据 | P0 | `crates/mir-image/src/hdr.rs:121` |
| F6 | 窗口模式 `on_start` 早于渲染器初始化，与 headless 行为不一致 | P0 | `crates/mir-core/src/lib.rs:257`、`crates/mir-core/src/lib.rs:273` |
| F7 | 物理 `remove_body` 在后端失败时先删 `owners`，破坏句柄表一致性 | P0 | `crates/mir-physics/src/runtime.rs:190` |
| F8 | Vulkan 纹理上传仍使用 `dstImageLayout=UNDEFINED`，存在已记录校验错误 | P0 | `crates/mir-render/src/vulkan/texture.rs:303`、`README.md:1132` |

### 1.2 建议项（Should Fix）

| ID | 问题 | 优先级 | 主要位置 |
|---|---|---|---|
| S1 | `unsafe` 缺少 `// SAFETY:` 且 `#![forbid(unsafe_code)]` 覆盖不一致 | P1 | `crates/mir-render/src/vulkan/material.rs:41`、`crates/mir-render/src/vulkan/frame.rs:143`、`tools/mir-vulkan-probe/src/main.rs`、各 crate `lib.rs` |
| S2 | 5 条 `unused_dependencies` manifest 警告 | P1 | `crates/mir-editor-egui/Cargo.toml:8`、`crates/mir-editor-gpui/Cargo.toml:8`、`crates/mir-editor-ui/Cargo.toml:8`、`crates/miriya-editor/Cargo.toml:12`、`crates/miriya-editor/Cargo.toml:14` |
| S3 | README 工具链说明与 `rust-toolchain.toml` 不一致 | P1 | `README.md:395`、`README.md:862`、`README.md:1141`、`rust-toolchain.toml:2` |
| S4 | `AssetServer::register_snapshot` 产物与 `SceneSnapshot` 格式不匹配 | P1 | `crates/mir-asset/src/server.rs:18`、`crates/mir-asset/src/server.rs:212`、`crates/mir-scene/src/serialize.rs:25` |
| S5 | KTX2 到 GPU 的 `Ktx2Data -> TextureData` 转换链路不完整 | P1 | `crates/mir-render/src/texture.rs:4`、`crates/mir-image/src/ktx2.rs:140`、`crates/mir-render/src/texture.rs:104` |
| S6 | `TextureData::new` 极端尺寸 `expect` panic 与未检查加法 | P2 | `crates/mir-render/src/texture.rs:136`、`crates/mir-render/src/texture.rs:144` |

### 1.3 总体验收门槛

- `cargo check --workspace`、`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿且 0 条 `unused_dependencies` 警告。
- 新增/更新的单元与集成回归覆盖下文中每个 F/S 项。
- 窗口模式：`cargo run -- --frames 120` + `--backend=wgpu` 与 `--backend=vulkan` 均能正常启动、退出且无崩溃。
- Vulkan 校验层：`cargo run -- --backend=vulkan --frames 120` 在 debug + validation 下无 `VUID-vkCmdCopyBufferToImage-dstImageLayout-01396` 及新增错误。
- headless：`cargo run -- --headless --frames 1000 --no-validation` 保持通过。
- 文档：`README.md` 的工具链说明与仓库实际 `rust-toolchain.toml` 一致。
- 所有涉及公共 API/资产格式的改动在实施前补齐 ADR/RFC 或明确记录为 bugfix 边界内变更。

## 2. Must Fix 修复方案

### F1. wgpu 11-11-10 HDR 格式映射

**问题现状**
- `crates/mir-render/src/wgpu/resources.rs:77` 将 `ImageFormat::B10G11R11Ufloat` 映射为 `TextureFormat::Rgb10a2Unorm`。
- Vulkan 侧在 `crates/mir-render/src/vulkan/texture.rs:35` 正确映射为 `vk::Format::B10G11R11_UFLOAT_PACK32`。
- 当前 `wgpu 30.0.2` 存在 `TextureFormat::Rg11b10Ufloat`，与 Vulkan 的 `B10G11R11_UFLOAT_PACK32` 对应（位布局 R=11、G=11、B=10 的无符号浮点打包格式）。
- 当前测试 `format_mapping_is_complete` 只断言 3 个格式，未覆盖该分支。

**修复策略**
1. 在 `crates/mir-render/src/wgpu/resources.rs:77` 将分支改为 `TextureFormat::Rg11b10Ufloat`。
2. 扩展 `format_mapping_is_complete` 覆盖全部 6 个 `ImageFormat`，至少断言：
   - `B10G11R11Ufloat -> TextureFormat::Rg11b10Ufloat`
   - `R16G16B16A16Sfloat -> TextureFormat::Rgba16Float`
   - `R32Sfloat -> TextureFormat::R32Float`
3. 保持编译期穷尽 `match` 保证映射不漏项。
4. 在 wgpu 纹理上传测试中增加一个 `TextureData::new(ImageFormat::B10G11R11Ufloat, ...)` 构造并用 `TextureFormat::Rg11b10Ufloat` 校验的单元测试（不依赖真实 GPU；若环境支持则走 headless 上传）。

**回归测试**
- `cargo test -p mir-render format_mapping_is_complete`
- `cargo test -p mir-render`

**风险/兼容性**
- Vulkan 映射不变；仅修正 wgpu 路径。
- 若目标驱动不支持 `Rg11b10Ufloat` 作为采样/渲染格式，需按既有特性检测回退；当前该分支用于 `ImageFormat` 数据契约与纹理上传格式映射，不新增后端能力。

### F2. wgpu surface 失效恢复

**问题现状**
- `crates/mir-render/src/wgpu/render.rs:70-77`：
  - `Outdated` 调用 `self.resize(width, height)?` 后直接返回。
  - `Timeout | Occluded | Lost | Validation` 直接返回。
- `crates/mir-render/src/wgpu/surface.rs:73-75`：`resize` 在 `config.width == width && config.height == height` 时直接返回，不重新 `configure`。
- 因此 `Outdated` 且尺寸未变时不会重配 surface；`Lost` 也不重建 surface；`Suboptimal` 没有标记下一帧重配。

**修复策略**
1. 将“强制重配”与“尺寸变化”拆成两个明确操作：
   - `WgpuCore::resize(width, height)`：保留尺寸未变早退（普通 resize 事件避免重复配置），尺寸变化时更新 `config` 并 `configure`、重建 depth/HDR/post。
   - 新增 crate 私有 `WgpuCore::recover_surface(width, height)`（或 `force_reconfigure_surface`）：`Outdated` / `Suboptimal` 强制 `surface.configure(&self.device, &config)`；重配前按需 `device.poll` 确保无在飞帧引用旧 surface。
2. `render_frame` 分支改为：
   - `Success(texture)`：正常渲染。
   - `Suboptimal(texture)`：本帧继续渲染，但设置 `surface_outdated = true`，下一帧开始前强制重配。
   - `Outdated`：调用强制重配；不渲染本帧；若重配失败则返回错误（由 `RenderContext::frame_error` 暴露，不再静默 `Ok(())`）。
   - `Lost`：标记 `surface_needs_recreate = true`。wgpu 文档要求重建 surface（`Instance::create_surface` 后 `configure`），该操作依赖窗口/display raw handle；不能在窗口失效后做。可执行路径有两个：
     - 方案 A（推荐）：给 `RenderContext`/`ActiveBackend` 增加一个 crate 内/公开的 `refresh_surface(window, display)` 入口（或由 `FrameDriver` 在窗口仍有效时触发重建），先 `device.poll`，置空旧 surface，再用当前 raw handle 创建新 surface 并 `configure`；窗口销毁时由 F3 的 `release_window_surface` 兜底。
     - 方案 B：`Lost` 返回错误并请求上层退出/重建。行为安全但不具备恢复能力，作为方案 A 不可行时的退路。
   - `Timeout` / `Occluded`：属于临时状态，保持跳过本帧，不报错；不要再与 `Lost`/`Validation` 合并处理。
   - `Validation`：返回/记录错误（由 `frame_error` 暴露），不要静默吞掉。
3. `WgpuCore` 增加 `surface_outdated: bool` / `surface_needs_recreate: bool` 状态（与 Vulkan 的 `swapchain_outdated` 风格一致）。
4. `RenderContext::end_frame` 已负责把 `render_frame` 错误写入 `frame_error`，确保 `Outdated`/`Validation` 的错误能上报；`Timeout`/`Occluded` 保留静默跳过。
5. 若采用 `refresh_surface` 方案，公共 API 变更需在 PR 中说明并评估是否补 ADR（涉及渲染生命周期）。

**备选方案与取舍**
- 方案 A（推荐）：`Outdated/Suboptimal` 强制重配，`Lost` 通过窗口生命周期回调重建 surface；改动主要集中在 `RenderContext`/`ActiveBackend`/`WgpuCore` 与 `mir-core::FrameDriver`。
- 方案 B：`Lost` 直接返回错误并让应用退出；简单但用户体验差，作为退路。
- 方案 C：长期保存 raw handle 以自行重建 surface；违反 raw-window-handle 生命周期安全约束，否决。

**回归测试**
- `mir-render` 增加可注入/可模拟的 `SurfaceAcquisition` 纯函数映射测试（将 `CurrentSurfaceTexture` 分支决策抽成纯函数或状态机），断言：
  - `Suboptimal` -> 本帧渲染 + 下一帧强制 configure。
  - `Outdated` -> 强制 configure 且不渲染。
  - `Lost` -> 标记需重建，不静默成功。
  - `Timeout`/`Occluded` -> 跳过帧、不报错。
  - `Validation` -> 返回/记录错误。
- 保留 `resize` 尺寸未变早退，新增“同尺寸 resize 不重建、强制重配会 configure”的单元测试（通过 `WgpuCore` 或抽离的纯状态 helper 测试）。
- 手动 smoke：`cargo run -- --frames 120` 最小化恢复、拖拽 resize 后画面继续输出。

**涉及文件**
- `crates/mir-render/src/wgpu/render.rs`
- `crates/mir-render/src/wgpu/surface.rs`
- `crates/mir-render/src/wgpu/mod.rs`
- `crates/mir-render/src/backend.rs`
- `crates/mir-render/src/lib.rs`（若增加窗口有效期的恢复入口）
- `crates/mir-core/src/lib.rs`（FrameDriver 生命周期联动，配合 F3/F6）

### F3. 窗口与 surface 生命周期（raw-window-handle 安全约束）

**问题现状**
- `crates/mir-window/src/lib.rs:147-150`：`exiting` 先 `on_window_destroyed()`，随后 `self.window = None`。
- `crates/mir-core/src/lib.rs:209-211`：`on_window_destroyed` 只调用 `renderer.wait_for_gpu()`；渲染后端（含 surface）仍然存活，直到之后 `Engine::run` 返回、`FrameDriver`/`EngineContext` 析构。
- `crates/mir-render/src/wgpu/init.rs:175-178` 的 `unsafe` 注释明确要求窗口与 display 至少存活到 `WgpuCore` 销毁；`crates/mir-render/src/wgpu/resources.rs:311-314` 才将 `surface = None`。
- Vulkan 侧同样在 `VulkanCore::drop`（`crates/mir-render/src/vulkan/mod.rs:186` 起）才销毁 surface，而 `mir-window` 已丢弃窗口。
- 结果：驱动层 surface 持有的 raw window handle 在销毁前已失效，存在 UAF/崩溃/校验错误风险。

**修复策略**
1. 明确所有权与销毁顺序：**窗口必须比 surface/交换链活得更久**。选择“在窗口仍有效时显式释放渲染 surface 资源”的最小改动方案：
   - 为 `RenderContext` 增加 `pub fn release_window_surface(&mut self)`（或 `shutdown_surface`）：
     - 先等待 GPU 空闲（wgpu `device.poll`；Vulkan `device_wait_idle` + flush deletions）。
     - 置空/销毁 surface 相关资源：wgpu 侧 `surface = None`、`config = None` 并可保留 device/其它 GPU 资源；Vulkan 侧销毁 swapchain/imageviews/surface，保留 device 与资源（headless 语义）。
     - 设置 `surface_released = true`，后续 `resize/render_frame` 对无 surface 走安全空操作。
   - `FrameDriver::on_window_destroyed` 改为调用 `self.ctx.renderer.release_window_surface()`（替代/包含现有 `wait_for_gpu`）。
   - 保证 `on_window_destroyed` 在 `mir-window::Runner::exiting` 中、窗口仍然有效时调用；之后 `self.window = None` 安全。
   - `WgpuCore`/`VulkanCore` 的 `Drop` 仍需防御性置空，但正常退出路径已不再依赖窗口已失效后的 Drop。
   - `RenderContext::drop`/`EngineContext` 析构时若 surface 已释放，不再访问 raw handle。
2. 若后续需要支持“窗口销毁后仍保留设备并重新开窗”，可在 `release_window_surface` 中保留 device，但不保留任何 raw handle；本次不新增跨窗口复用 API。
3. `mir-window` 的 `on_window_destroyed` 文档补一句：回调期间窗口/raw handle 仍有效，渲染层必须在此释放所有依赖窗口的 GPU surface；`mir-render`/`mir-core` 的 `init_with_window` 文档同步更新，避免与实际释放时机矛盾。
4. 检查 `Engine::run` 中的 `on_exit`：确保 `on_exit` 不访问已释放的 surface（或明确 surface 已释放，应用只能做 CPU 清理）。

**考虑过的替代方案**
- 方案 A（推荐，最小改动）：在 `on_window_destroyed` 提前释放 surface/backend 的窗口相关资源。
- 方案 B：调整 `Runner` 让窗口比 `Engine` 活得更久（窗口放入外部持有、在 `Engine::run` 返回后销毁）：改动跨越 `mir-window` 公共 API 与事件循环所有权，影响面大且 `winit` `EventLoop::run_app` 与窗口生命周期耦合，暂不选。
- 方案 C：`WgpuCore`/`VulkanCore` 自己保存 `Arc<Window>`：会把窗口所有权渗入渲染层，破坏分层并可能造成引用环，否决。

**回归测试**
- `mir-core`：为 `EngineContext`/`FrameDriver` 增加不依赖真实窗口的测试入口（或 mock `RenderContext` 状态）验证 `on_window_destroyed` 会调用释放 surface 的接口；现有 `EngineContext::on_window_event` 生命周期测试保留。
- `mir-render`：增加“surface 释放后 `render_frame` / `resize` 不 panic、返回安全空操作”的单元测试（headless 环境可构造无 surface 的 `RenderContext` 状态，或通过现有 `init()` 路径验证）。
- `mir-window`：在独立示例/手动清单中验证关闭窗口路径无 panic；无法在无头 CI 驱动真实窗口时，将手动验证项写入 PR 说明。

**涉及文件**
- `crates/mir-window/src/lib.rs`（文档/回调语义，必要时调整 `exiting` 顺序注释）
- `crates/mir-core/src/lib.rs`（`FrameDriver::on_window_destroyed`）
- `crates/mir-render/src/lib.rs`（`RenderContext::release_window_surface`）
- `crates/mir-render/src/backend.rs`（`ActiveBackend::release_surface`）
- `crates/mir-render/src/wgpu/{mod,resources}.rs`、`crates/mir-render/src/vulkan/{mod,swapchain}.rs`

### F4. `.miasset` 容器头长度校验与分配上限

**问题现状**
- `crates/mir-asset/src/container.rs:107`：`let mut payload = Vec::with_capacity(header.uncompressed_len as usize);`
- `ContainerHeader::validate()`（`crates/mir-asset/src/container.rs:38`）只校验 magic/version/schema_hash，未校验 `block_count` 与 `uncompressed_len` 的合理关系。
- `uncompressed_len` 是 u64，直接 `as usize` 在 32 位平台可截断；在 64 位平台可触发极大分配/容量溢出 panic/OOM。
- 每块 `zstd::bulk::decompress(..., BLOCK_SIZE)` 上限为 64 KiB；真实编码时 `block_count = ceil(uncompressed_len / BLOCK_SIZE)`（空 payload 为 0），但解码前没有按文件长度/块上限校验。

**修复策略**
1. 在 `decode` 解头后、分配前增加独立校验函数（如 `validate_payload_layout(&header, bytes.len())`），全部返回 `AssetError::Corrupt` 或 `AssetError::Unsupported`：
   - `uncompressed_len` 必须能转换为 `usize`（`usize::try_from`），否则 `Corrupt("容器未压缩长度超出当前平台")`。
   - 若 `uncompressed_len == 0`，要求 `block_count == 0`；若 `block_count == 0` 且 `uncompressed_len != 0` 报 `Corrupt`。
   - `block_count` 必须等于 `uncompressed_len.div_ceil(BLOCK_SIZE as u64)`（空 payload 对应 0），不匹配直接 `Corrupt`。
   - 文件级快速校验：`rest.len() >= block_count * 4`（用 `checked_mul`），避免超大 `block_count` 造成空循环开销或后续逻辑溢出。
   - 避免任意魔法上限，直接由格式约束推导：对非空 payload，应有 `(block_count - 1) * BLOCK_SIZE < uncompressed_len <= block_count * BLOCK_SIZE`；空 payload 则两者均为 0。这即可阻止头声称极大长度但文件只有几百字节，同时无需硬编码内存上限。
   - 可选：读取每块长度前限制 `length <= 合理 zstd 压缩块上限`（按 zstd 帧上限或 `BLOCK_SIZE * 2` 合理值验证；若不确定则依赖文件剩余长度限制）。
   - 在循环中每解压一块后检查累计 `payload.len()` 不超过 `uncompressed_len`（防止异常 zstd 流超预期）。
2. 将 `Vec::with_capacity(header.uncompressed_len as usize)` 改为：
   - 仅在校验通过后 `Vec::with_capacity(usize::try_from(header.uncompressed_len)?)`；或更稳妥：`let mut payload = Vec::new();` + `payload.try_reserve_exact(uncompressed_len)`，失败返回 `AssetError::Corrupt("容器分配失败")`。
   - 循环中使用 `payload.extend_from_slice(&block)` 前先检查长度不超 `uncompressed_len`。
3. 保留末尾长度精确相等、checksum、无尾部多余字节检查。

**兼容性说明**
- 现有 `encode_impl` 对空 payload 产生 `block_count=0, uncompressed_len=0`；对非空 payload 的 `block_count = ceil(len / BLOCK_SIZE)`，与上述推导一致。需新增空 payload 往返测试确认不破坏现有行为。

**回归测试**
- `roundtrip_empty_payload`：`encode(&[])` -> `decode` 得到空 `Vec`。
- 构造恶意头（通过 `postcard::to_allocvec(&ContainerHeader { ... })` 或反序列化改写 + 校验字段）：
  - `uncompressed_len = u64::MAX`，`block_count = 1` -> `Corrupt`，且不触发 OOM。
  - `uncompressed_len = 1 TiB`，`block_count = 1` -> `Corrupt`（超出块上界关系）。
  - `block_count = 1` 但 `rest` 不足 4 字节 -> `Corrupt`。
  - `block_count = u32::MAX` 但文件很短 -> 在循环前因 `block_count * 4 > rest.len()` 快速失败。
  - 篡改某块解压后长度不匹配（现有测试保留）。
- `cargo test -p mir-asset container`

**涉及文件**
- `crates/mir-asset/src/container.rs`
- 如增加公开上限常量/错误变体，需同步 `crates/mir-asset/src/lib.rs` 导出与 `README.md` §14 资产格式说明

### F5. HDR RLE 前置长度检查

**问题现状**
- `crates/mir-image/src/hdr.rs:117-126` 在解码前计算未压缩 `pixel_bytes = width * height * 4`，并要求 `bytes.len() >= cursor + pixel_bytes`。
- Radiance RLE 压缩后字节流通常远小于未压缩大小；该检查会把合法高压缩率 RLE 文件误判为 `Corrupt`。
- `decode_scanline` 已逐扫描线/逐通道检查边界，能正确处理截断，因此前置检查既多余又错误。

**修复策略**
1. 删除 `if bytes.len() < cursor + pixel_bytes` 整个前置检查，仅保留 `pixel_bytes` 溢出计算用于后续输出分配（`HdrImageData::new` 也会校验）。
2. 在 `decode_scanline` 中保持/加强边界检查：
   - `is_rle` 判断已用 `bytes.get(offset..offset + 4)`，注意 `offset + 4` 可能溢出：改为 `offset.checked_add(4)` 或先检查 `bytes.len().saturating_sub(offset) >= 4`。
   - 非 RLE 分支 `bytes.get(offset..offset + length)` 的 `offset + length` 用 `checked_add` 防止溢出（防御性更好）。
   - 逐扫描线检查失败返回 `Corrupt("HDR 像素数据不足")` 或具体 RLE 错误；确保截断的普通/RLE 文件仍报 `Corrupt`。
3. 保留 `width/height` 的 `MAX_DIMENSION` 检查与 `HdrImageData::new` 的尺寸/长度校验。

**回归测试**
- 新增高压缩率 RLE fixture：例如 `width = 256, height = 16` 的纯色扫描线，每通道用多个 `128+run` 游程编码（`2,2,1,0` 头 + 每通道拆分的 run；注意 RLE count 最大 255、run 最大 127），断言 `decode_hdr` 成功且像素值正确。
- 新增截断 RLE 测试：上述 fixture 删除尾部 1 字节 -> `Err(ImageError::Corrupt(_))`。
- 现有 `malformed_inputs_are_errors`、`parse_rle_run_and_literal` 保留并通过。
- `cargo test -p mir-image hdr`

**涉及文件**
- `crates/mir-image/src/hdr.rs`

**风险/兼容性**
- 去掉未压缩长度前置检查后，截断的非 RLE 文件会在第一行缺失时由 `decode_scanline` 返回 `Corrupt`；若某行恰好是 RLE 头但数据不足，同样由 RLE 分支返回 `Corrupt`。需用现有负例覆盖。
- 不改变公开 API 或 `HdrImageData` 格式。

### F6. 窗口模式 `on_start` 时机

**问题现状**
- `Engine::run`（`crates/mir-core/src/lib.rs:257`）在调用 `mir_window::run`（创建窗口）前执行 `driver.app.on_start(&mut driver.ctx)`。
- 渲染器实际在 `FrameDriver::on_window_created`（`crates/mir-core/src/lib.rs:198`）才通过 `init_with_window` 初始化。
- `Engine::run_headless`（`crates/mir-core/src/lib.rs:273-274`）先 `ctx.renderer.init()` 再 `app.on_start`。
- 差异导致窗口模式下 `on_start` 调 `create_mesh`/`create_texture`/`create_material` 返回 `NotInitialized`，而 headless 成功；示例应用靠 `on_render` 惰性创建掩盖了该问题。

**修复策略**
1. 统一语义：**渲染器初始化完成后才调用 `app.on_start`**，且所有 `on_start` 回调只调用一次。
2. 窗口路径实现方式（推荐方案 A）：
   - 在 `FrameDriver` 增加 `started: bool`（或 `pending_start: bool`）。
   - `Engine::run` 不再在 `mir_window::run` 前调用 `on_start`；`FrameDriver::on_window_created` 成功初始化渲染器后调用 `self.app.on_start(&mut self.ctx)` 并置 `started = true`。
   - 若 `init_with_window` 失败：先记录错误并 `request_exit()`；无论成功与否都应调用一次 `on_start`（与 headless 即使 `init` 全部失败仍调用 `on_start` 的行为一致），再在失败时请求退出。
   - `mir-window::Runner::resumed` 已用 `self.window.is_some()` 保证窗口只创建一次；`started` 标志作为额外防御。
   - 如果事件循环未创建窗口就退出（极端失败），在 `Engine::run` 的 `mir_window::run` 返回后检查 `driver.started`，若未启动则补调 `on_start`（在 `on_exit` 之前），保证 `on_start -> on_exit` 成对。
3. 同时调整文档注释：
   - `AppState::on_start` 文档说明：渲染器（窗口路径在窗口/交换链创建后，headless 在 `renderer.init()` 后）已初始化，可安全创建 GPU 资源。
   - `Engine::run` / `run_headless` 文档说明同样的回调顺序。
4. 现有示例应用 `miriya-app` 的惰性初始化仍可保留。

**备选方案**
- 方案 B：在 `Engine::run` 中先创建窗口并初始化渲染器，再调用 `on_start` 并进入事件循环；需要重排 `mir-window` API（拆分 `create_window` 与 `run`），涉及公共 API 变更且 `winit` 事件循环要求窗口在 `resumed` 内创建。不选。
- 方案 C：保持现状但文档说明 `on_start` 不可创建 GPU 资源；与 headless 不一致且 API 语义易错，不选。

**回归测试**
- `mir-core` 单元测试：
  - `Engine::run_headless` 已有 `CountingApp` 测试可断言 `started == true` 且在 `on_start` 中 `ctx.renderer.status()` 非 `Uninitialized`（headless 已满足）。
  - 为窗口路径提取不依赖真实窗口的 `FrameDriver` 启动状态机测试：验证 `on_start` 在 `renderer_initialized` 之后调用且仅一次。若 `init_with_window` 依赖真实窗口，则把“初始化成功/失败后调用 `on_start`”逻辑抽成纯函数测试。
  - 增加测试应用：`on_start` 中调用 `ctx.renderer.create_texture` 并断言不是 `Err(NotInitialized)`（headless 可直接跑；窗口模式作为手动/示例验证）。
- 手动 smoke：`cargo run -- --frames 10` 启动日志顺序为渲染初始化之后才打印 `on_start` 日志。

**涉及文件**
- `crates/mir-core/src/lib.rs`
- `crates/miriya-app/src/main.rs`（可选：在 `on_start` 注释/日志体现初始化顺序；不改行为）

### F7. 物理 `remove_body` 失败后的句柄表一致性

**问题现状**
- `crates/mir-physics/src/runtime.rs:190-200`：
  - 先 `self.owners.remove(&owner)` 取出 `body`。
  - 再调用 `self.backend.remove_body(body)?`。
  - 后端失败时直接返回错误，`owners` 已删除但 `bodies` 与 `colliders` 仍存在；与 `remove_collider`（先 backend 成功再删映射，`crates/mir-physics/src/runtime.rs:260-263`）不一致。
- 后续 `body_for(owner)` 返回 `None`，但 `colliders` 中仍可能指向该 `body`，`owner_of(body)` 仍返回旧 owner，造成悬挂状态。

**修复策略**
1. 调整 `remove_body`：
   - 先 `get(&owner).copied()` 只读查询，不存在时返回现有错误。
   - 调用 `self.backend.remove_body(body)?`。
   - 后端成功后再删除 `owners`、`bodies`，并 `colliders.retain(|_, attached| *attached != body)`。
   - 保持与 `remove_collider` 一致的“后端成功才改本地表”原则。
2. 检查其它类似先改本地表再调 backend 的路径（`attach_body` 已是先 backend 再 insert；`remove_collider` 已正确；`create_world`/`destroy_world` 在失败时不置 `world_created` 正确；建议在 PR 中顺带审查全部 `runtime.rs` 方法）。
3. 错误语义：未知 owner 当前返回 `PhysicsError::Backend("no physics body ...")`，而注释写 `InvalidBody`；本次保持现有错误变体以免破坏调用方，如需修正错误类型需在兼容性说明中单列。

**回归测试**
- 增加错误注入 mock 后端测试（放 `crates/mir-physics/src/runtime.rs` 的 `#[cfg(test)]` 内，mock 不进生产 crate）：
  - mock `remove_body` 返回 `Err(PhysicsError::Backend("injected"))`。
  - 断言 `remove_body(owner)` 返回错误。
  - 断言 `body_for(owner)` 仍为 `Some(body)`、`owner_of(body)` 仍为 `Some(owner)`、`collider_owner(collider)` 仍为 `Some(owner)`。
  - 随后将 mock 设置成功并再次 `remove_body(owner)`，断言所有映射被清理。
- 现有 `handle_table_tracks_owners_and_rejects_stale_entries` 保留。
- `cargo test -p mir-physics`

**涉及文件**
- `crates/mir-physics/src/runtime.rs`

### F8. Vulkan 纹理上传布局校验错误

**问题现状**
- `crates/mir-render/src/vulkan/texture.rs:242-334`：`copy_texture_blocking` 录制命令缓冲时：
  - 没有先对 image 做 `UNDEFINED -> TRANSFER_DST_OPTIMAL` barrier。
  - `cmd_copy_buffer_to_image`（`texture.rs:303-309`）直接传 `vk::ImageLayout::UNDEFINED`。
  - 之后仅有一个 `TRANSFER_WRITE -> SHADER_READ` barrier，旧布局却写 `UNDEFINED`（`texture.rs:281`），与实际布局状态不符。
- `README.md:1132-1133` 已记录 `VUID-vkCmdCopyBufferToImage-dstImageLayout-01396`，解决前 Vulkan 回退纹理上传在校验层报错。

**修复策略**
1. 在 `copy_texture_blocking` 中按 Vulkan 规范补全布局转换：
   - 阶段 1（拷贝前）：`vk::ImageMemoryBarrier`：
     - `old_layout = UNDEFINED`
     - `new_layout = TRANSFER_DST_OPTIMAL`
     - `src_access_mask = empty()`（UNDEFINED 无需等待）
     - `dst_access_mask = TRANSFER_WRITE`
     - `src_queue_family_index = IGNORED`、`dst_queue_family_index = IGNORED`
     - `subresource_range` 覆盖全部 mip（base 0, level_count `data.mip_levels()`, aspect, layer 0/1）
     - 使用 `cmd_pipeline_barrier(TOP_OF_PIPE, TRANSFER, ...)`（或 `TRANSFER -> TRANSFER` 以确保拷贝前完成布局转换）。
   - 阶段 2：`cmd_copy_buffer_to_image(..., vk::ImageLayout::TRANSFER_DST_OPTIMAL, &regions)`。
   - 阶段 3（拷贝后）：现有 barrier 改为：
     - `src_access_mask = TRANSFER_WRITE`
     - `dst_access_mask = SHADER_READ`
     - `old_layout = TRANSFER_DST_OPTIMAL`
     - `new_layout = SHADER_READ_ONLY_OPTIMAL`
     - `src_stage = TRANSFER`、`dst_stage = FRAGMENT_SHADER`（如有顶点/计算采样需要可扩展）
   - 以上三段在同一个 `transfer_command_buffer` 中顺序录制，随后 `end` + `queue_submit` + `queue_wait_idle` 保持不变。
2. 检查 `create_texture` 中 `image` 创建 `initial_layout(UNDEFINED)` 与上述阶段匹配（`texture.rs:78`）。
3. 更新 `README.md:1132-1133` 的遗留说明：修复后在已知问题中标注已解决或移除该项；若无法在本环境复跑校验层，PR 需明确记录“代码已修复，待有 Vulkan 校验层环境验收”，不要谎报已复验。
4. 搜索全仓库其它 `cmd_copy_buffer_to_image` / `cmd_blit_image` 调用，确认没有遗漏的布局转换。

**回归测试/验收**
- 单测：可构造 `TextureData` 并调用 headless Vulkan `create_texture`（若环境支持 Vulkan 设备）；无设备时至少通过代码路径检查和 `cargo check`。
- 实机/校验层：`cargo run -- --backend=vulkan --frames 120`（debug，validation 开启）验证不再出现 `VUID-vkCmdCopyBufferToImage-dstImageLayout-01396`。
- `cargo test -p mir-render` 确认现有 Vulkan 单测无回归。

**涉及文件**
- `crates/mir-render/src/vulkan/texture.rs`
- `README.md`（已知问题条目更新）

## 3. Should Fix 修复方案

### S1. `unsafe` / `// SAFETY:` 与 `#![forbid(unsafe_code)]` 规范

**现状**
- 仅 `mir-physics`、`mir-ecs`、`mir-editor-core`、`mir-input`、`mir-gameplay` 声明 `#![forbid(unsafe_code)]`。
- `crates/mir-render/src/vulkan/material.rs:41`、`:50`，`crates/mir-render/src/vulkan/frame.rs:143` 等块缺少紧邻 `// SAFETY:`；`tools/mir-vulkan-probe/src/main.rs` 多处 `unsafe` 缺少注释。
- 需核对 `#[allow(dead_code)]` 等临时标记是否必要。

**方案**
1. 逐处审计 `crates/mir-render/src/vulkan/**` 与 `tools/mir-vulkan-probe/src/main.rs` 的每个 `unsafe` 块：
   - 为每个 `unsafe` 操作添加紧邻上一行的 `// SAFETY: ...`，说明句柄有效、同步保证、切片生命周期、FFI 前置条件。
   - 对 builder 切片临时数组问题（README §14.2 第 10 条提到的同类模式）做一次集中检查，避免 release 下悬垂指针。
2. 给不需要 `unsafe` 的底层 crate 在 `src/lib.rs` 顶部补 `#![forbid(unsafe_code)]`（逐 crate 检查是否已有 FFI/平台边界；有 unsafe 边界的 crate 不盲目加，改为保留审阅并有注释）。建议清单：
   - `mir-core`、`mir-math`、`mir-log`、`mir-serialize`、`mir-asset`、`mir-scene`、`mir-image` 等纯 Rust crate 可加根级 forbid（逐一确认无 unsafe）。
   - `mir-render` 根含 `unsafe`（wgpu create_surface / Vulkan），不加根级 forbid；可在 `texture.rs`、`geometry.rs` 等纯模块加 forbid，前提是确认模块内无 unsafe。
   - 后续新建或空壳 crate 默认加 `#![forbid(unsafe_code)]`。
3. 对 `mir-physics`、`mir-ecs` 等已有 forbid 的 crate 保持不回退。

**回归测试**
- `cargo clippy --workspace --all-targets -- -D warnings` 通过。
- 可用 `rg` 检查 `unsafe {` 前一行是否含 `// SAFETY:`，人工复核剩余 FFI 边界。
- 不引入 `unsafe` 用于性能“优化”或绕过所有权。

**涉及文件**
- `crates/mir-render/src/vulkan/*.rs`（逐块 SAFETY 注释）
- `tools/mir-vulkan-probe/src/main.rs`
- 各纯 Rust crate 的 `src/lib.rs`（按审计结果加 forbid）

### S2. 清理 5 条 `unused_dependencies` 警告

**现状**
- `cargo check/clippy` 报告：
  - `crates/mir-editor-egui/Cargo.toml:8`：`mir-editor-ui`
  - `crates/mir-editor-gpui/Cargo.toml:8`：`mir-editor-ui`
  - `crates/mir-editor-ui/Cargo.toml:8`：`mir-editor-core`
  - `crates/miriya-editor/Cargo.toml:12`：`miriya-engine`
  - `crates/miriya-editor/Cargo.toml:14`：`mir-editor-ui`

**方案**
1. 先确认这些空壳 crate 的预期依赖关系与后续里程碑（README §14.2 第 9 条、M12 计划）：
   - 推荐方案 a：移除上述 5 条当前未使用依赖（保持最小依赖面，后续实现时再加回，并在提交说明注明）；待 M12 实现时按实际代码重新加入并更新依赖文档。
   - 方案 b：若团队希望固定 crate 依赖图，可在 workspace lints 中允许特定 crate 的 `unused_dependencies` 并写注释说明；但这会掩盖真实未用依赖，不推荐。
2. 检查根 `Cargo.toml` 的 `workspace.lints` 是否存在统一 lint 配置；若没有，不新增全局 `allow`，仅做依赖清理。
3. 更新 `README.md` 中关于这些 crate 依赖/空壳现状的描述（若提到依赖关系）。

**验收**
- `cargo clippy --workspace --all-targets -- -D warnings` 无 `unused_dependencies` 警告。
- `cargo check --workspace` 干净。
- `cargo check -p miriya-editor --all-features` 通过，feature 组合不受影响。

### S3. 工具链文档与 `rust-toolchain.toml` 对齐

**现状**
- `rust-toolchain.toml:2` 为 `channel = "nightly"`。
- `README.md:395` 写 `rust-toolchain.toml # stable`；`README.md:862-863` 写“只使用稳定版 Rust（stable）……固定 stable 通道（本机解析为 1.100.0）”；`README.md:1141` 写“需要 Rust stable（rust-toolchain.toml 固定为 stable，本机解析为 1.100.0）”。
- AGENTS.md 已在“命令陷阱”中记录该不一致，但文档本身易误导。

**方案**
1. 以仓库事实为准，统一改为：
   - `rust-toolchain.toml` 当前固定 `nightly`（写出具体内容；若只有 `channel = "nightly"` 则如实描述）。
   - 说明“发布/CI 目标仍遵守 stable 特性约束（如适用），nightly 仅用于工具链解析”，避免与 §14 的门禁表述冲突；具体措辞以 `rust-toolchain.toml` 和根 `Cargo.toml` 的 `rust-version`/edition 为准。
2. 同时检查 `README.md` 中 `stable`/`nightly` 相关其他位置（`rg -n "stable|1.100|nightly"`），统一到同一表述；`AGENTS.md` 的已知陷阱条目在文档修正后保留或改为历史说明（是否改 AGENTS 取决于是否仍希望提醒）。
3. 如项目决定未来切回 stable，则反向调整 `rust-toolchain.toml` 与文档并在 PR 中说明；本次仅做文档一致性修复，不改工具链文件。

**验收**
- `rg -n "stable|nightly" README.md rust-toolchain.toml` 结果无矛盾。
- 文档改动不影响构建。

### S4. `AssetServer::register_snapshot` 与场景格式对齐

**现状**
- `crates/mir-asset/src/server.rs:18`：`const SCENE_SCHEMA_HASH: u32 = 0x6d69_4d41; // "miMA"`
- `crates/mir-scene/src/serialize.rs:25`：`SCENE_SCHEMA_HASH = fnv1a("mir-scene::SceneSnapshot@v2")`
- `AssetServer::register_snapshot`（`server.rs:212-229`）把 `mir_serialize::encode(&Vec::<u8>::new(), SCENE_SCHEMA_HASH)` 放进 `NativeAsset::Scene`，实际编码的是空 `Vec<u8>` 而非 `SceneSnapshot`；任何 `decode_scene` 调用都会因 schema/内容不匹配失败。
- 当前仓库中未找到 `register_snapshot` 调用方，但它是 public API，且注释称“供 CLI cook 使用”。

**方案**
1. 先确定 API 语义和依赖方向：
   - `mir-asset` 当前依赖 `mir-image`、`mir-math`、`mir-render`、`mir-serialize`；**不依赖 `mir-scene`**。
   - 场景快照的真正编码类型 `SceneSnapshot`/`SCENE_SCHEMA_HASH` 属于 `mir-scene`。若 `mir-asset` 直接使用 `mir-scene` 会引入新依赖，需确认依赖方向：架构中 `mir-scene` 是运行时层、`mir-asset` 是数据层；数据层不应反向依赖运行时场景（违反分层）。因此不要简单给 `mir-asset` 加 `mir-scene` 依赖。
   - 推荐方案 A：**改造该误导性 API**：
     - 选项 A1：将 `register_snapshot` 改为接收调用方已编码好的场景快照字节（`register_snapshot(name, encoded_scene_bytes)`），`mir-asset` 只存 `NativeAsset::Scene(bytes)`，不自行编码，也无需知道 `SCENE_SCHEMA_HASH`。同时移除本地 `SCENE_SCHEMA_HASH` 常量与空 `Vec` 编码逻辑；更新注释为“注册调用方提供的版本化场景快照字节”。若现有调用方为空，此 public API 变更风险低，但仍需在 PR 中列为 API 变更并考虑是否补 ADR/发布说明。
     - 选项 A2：保留无参数 `register_snapshot(name)` 但明确它只注册占位空场景字节，并改坏 hash 常量/文档说明“不是有效 SceneSnapshot，仅占位”；不推荐，因为 public API 仍可能被误用。
     - 选项 A3：将 `register_snapshot` 移到 `mir-scene` 或 `mir-build`/CLI 层（真正拥有 `SceneSnapshot` 编码能力的位置），在 `mir-asset` 中提供通用 `register_encoded_scene(name, bytes)` 或让 CLI 先 `encode_scene` 再注册。
   - 推荐组合：A1 或 A3（取决于 CLI cook 实际需求）；本方案倾向 A1：最小改动、保持 `mir-asset` 不依赖 `mir-scene`、避免伪造编码。
2. 若选择 A1，测试放在 `tests/` 或 `mir-asset` 单元：
   - 用 `mir_scene::encode_scene(&Scene::new(...))` 生成 bytes（只在集成测试/调用方使用 `mir-scene`，不污染 `mir-asset` 依赖），传给 `register_snapshot`，然后取出 `NativeAsset::Scene(bytes)` 并 `mir_scene::decode_scene(bytes)` 成功。
   - 断言注册后的资产 cache 状态为 Ready，重复注册幂等。
3. 如团队希望保留原签名并让 `mir-asset` 产出可解码场景，则必须评估给 `mir-asset` 增加 `mir-scene` 依赖的架构影响并先提 ADR（不推荐）。

**验收**
- 删除/替换错误 `SCENE_SCHEMA_HASH` 与空 `Vec` 编码。
- 新回归测试证明注册的场景字节可被 `decode_scene` 解码。
- `cargo test -p mir-asset` 与 `cargo test -p miriya-integration-tests asset_pipeline` 通过。

### S5. KTX2 到 GPU 的转换链路

**现状**
- `mir-asset` 可导入 `Ktx2Data`（`crates/mir-asset/src/asset.rs:24, 66`；`crates/mir-asset/src/importer/mod.rs:62`），`mir-image` 提供 `parse_ktx2` 与 `Ktx2Data`（`crates/mir-image/src/ktx2.rs:140-166`）。
- `crates/mir-render/src/texture.rs:4` 注释称应用层从 `Ktx2Data` 转换为 `TextureData`；但全仓库未找到 `Ktx2Data -> TextureData` 的函数实现，实际只有 `TextureData::new` / `from_rgba8`。
- `mir-render` 不依赖 `mir-image`，属于刻意分层（渲染层只接受纯数据）；因此转换函数的位置需要放在不破坏依赖方向的上层（`mir-asset` 已依赖 `mir-image` 和 `mir-render`，或 `miriya-app`/公共工具层）。

**方案**
1. 推荐在 `mir-asset` 提供转换辅助（因为它是唯一同时依赖 `mir-image` 与 `mir-render` 的 crate，符合现有依赖图）：
   - 新增纯函数 `pub fn texture_data_from_ktx2(data: &Ktx2Data) -> Result<TextureData, TextureDataError>`（放 `mir-asset/src/importer` 或 `asset.rs` 旁），并在 `lib.rs` 导出。
   - 转换规则：
     - 校验 `data.vk_format`：
       - `VK_FORMAT_R8G8B8A8_UNORM -> ImageFormat::R8G8B8A8Unorm`
       - `VK_FORMAT_R8G8B8A8_SRGB -> ImageFormat::R8G8B8A8Srgb`
       - 其它（当前 `parse_ktx2` 已拒绝，但防手工构造 `Ktx2Data`）-> `TextureDataError` 错误（可新增 `UnsupportedFormat` 变体）。
     - `width/height` 从 `Ktx2Data` 取；`mip_data` 由 `Ktx2Data::mip_data` 转 `MipRange { offset: try_from(mip.offset), length: try_from(mip.length) }`，转换溢出返回错误。
     - `bytes` = `data.bytes.clone()`（每个 mip 在 bytes 范围内的校验由 `TextureData::new` 完成）。
     - `mip_levels` 必须与 `mip_data.len()` 一致（`parse_ktx2` 保证；手工构造需校验）。
     - `array_layers == 1 && face_count == 1`（2D 单图限制，当前 `parse_ktx2` 已校验，转换再防御）。
   - 将 `mir-asset` 中 `NativeAsset::Ktx2` 或调用方（`miriya-app` 或 cook 工具）接入该转换与 `RenderContext::create_texture`；至少在集成测试中覆盖从 KTX2 fixture 到 `TextureData` 再到（headless）`create_texture` 的链路。
2. 若不希望在 `mir-asset` 增加渲染数据转换职责，则放在 `miriya-app`/未来的 asset-to-render 桥接层；但这样公共引擎能力不完整且测试分散。推荐 `mir-asset` 提供纯函数转换，不改变 `mir-render` 对 `mir-image` 的依赖。
3. 更新 `crates/mir-render/src/texture.rs:4` 注释，明确转换函数具体位置；更新 README 中 KTX2 “GPU 纹理采样在 wgpu 路径可用”的描述，确保与实际链路一致（若转换仅完成数据层、上传仍需调用方）。

**回归测试**
- `mir-asset` 单元测试：使用现有 `mir-image` KTX2 fixture 生成 `Ktx2Data`，调用 `texture_data_from_ktx2`，断言格式（UNORM/SRGB）、mip 范围、bytes 长度与 `TextureData::new` 校验通过。
- 负例：手工构造非法 `vk_format`、越界 mip 范围、`array_layers != 1`，断言返回错误。
- 集成测试：headless `RenderContext::init()`（若可用）创建该 `TextureData`，断言不返回 `NotInitialized`/格式错误（GPU 不可用时按现有测试惯例跳过或仅断言数据路径）。

**涉及文件**
- `crates/mir-asset/src/asset.rs` 或新 `crates/mir-asset/src/texture_convert.rs`（并在 `lib.rs` 导出）
- `crates/mir-render/src/texture.rs`（注释/错误变体如需要）
- `crates/miriya-app/src/main.rs`（可选：接入 Ktx2 演示路径）
- `README.md`（KTX2 链路说明）

### S6. `TextureData::new` 边界检查硬化

**现状**
- `crates/mir-render/src/texture.rs:133-136`：`checked_mul(...).expect("mip 尺寸在 u32 范围内不会溢出 usize")`；在 64 位平台 `u32::MAX * u32::MAX * 8` 超出 `usize` 最大值，`None` 后 `expect` panic。
- `texture.rs:144`：`let end = mip.offset + mip.length;` 在手工构造极大 `MipRange` 时可整数溢出 panic（debug）/回绕（release）。
- `TextureDataError` 已有 `InvalidDimensions`/`TooManyMips`/`MipSizeMismatch`/`MipOutOfRange`，缺少“尺寸/偏移溢出”的错误表达。

**方案**
1. 在 `TextureData::new` 循环前/内将 `expect` 改为返回明确错误：
   - 新增错误变体（如 `SizeOverflow { level: usize, width: u32, height: u32 }` 或 `Overflow { level: usize }`，带 `#[error]` 文本）。公共枚举新增变体属于半兼容变更（外部穷尽 match 会受影响），需在 PR 中说明；如不希望改公共枚举，可用现有错误变体承载溢出语义（`InvalidDimensions`/`MipOutOfRange`），但可诊断性较差。建议新增明确错误变体。
   - `checked_mul` 失败时返回 `Err(TextureDataError::SizeOverflow { level, width: level_width, height: level_height })`。
2. `end` 使用 `mip.offset.checked_add(mip.length).ok_or(...)`：
   - 可新增 `MipRangeOverflow { level: usize, offset: usize, length: usize }`，或在 `MipOutOfRange` 中用 `end = usize::MAX` 并注明溢出；推荐新增 `MipRangeOverflow`（更清晰）。
3. 可选：为 `TextureData::new` 增加合理尺寸上限（由后端 `device.limits().max_texture_dimension_2d` 约束在创建纹理时由 wgpu/Vulkan 报错）；本次只解决 panic/溢出，不新增硬编码尺寸上限，避免阻碍大纹理测试。
4. 保留既有单测 `invalid_dimensions_are_rejected`、`mip_size_mismatch_is_rejected`、`mip_out_of_range_is_rejected` 等，并新增：
   - `TextureData::new(ImageFormat::R16G16B16A16Sfloat, u32::MAX, u32::MAX, vec![MipRange { offset: 0, length: usize::MAX }], vec![])` -> 返回错误且不 panic。
   - `mip.offset = usize::MAX, length = 1` -> 返回溢出/越界错误，不 panic。
   - 合法边界：`1x1` 单 mip、多 mip 正常通过。

**涉及文件**
- `crates/mir-render/src/texture.rs`
- 若新增公共错误变体，确认 `crates/mir-render/src/lib.rs` 已 `pub use TextureDataError`（现有导出自动包含变体，无需改导出项）

## 4. 建议实施顺序与拆分

建议按依赖关系分 4 个 PR（每项独立可回归，避免大杂烩）：

1. **PR-1 渲染正确性（F1 + F8 + S6）**
   - F1 格式映射 + 全格式测试；F8 Vulkan 布局 barrier + 校验层验收；S6 防 panic。
   - 回归：`cargo test -p mir-render`；Vulkan 校验层 `--backend=vulkan`。
2. **PR-2 窗口/渲染生命周期与启动顺序（F2 + F3 + F6）**
   - 先落 `release_window_surface` 所有权安全底座（F3），再做 surface 恢复状态机（F2），最后调整 `on_start` 时机（F6）。
   - 回归：`mir-core`/`mir-render` 单元测试 + 窗口 smoke (`--frames 120`、resize/最小化恢复)。
   - 若 F2 的 `Lost` 重建需要改动 `RenderContext` 公共 API，补 ADR/RFC 后再实施。
3. **PR-3 资产/图像/物理健壮性（F4 + F5 + F7 + S4 + S5）**
   - F4 容器头校验 + 恶意头测试；F5 HDR RLE + 压缩 fixture；F7 物理回滚测试；S4 场景快照 API 对齐（public API 变更需评审）；S5 KTX2 转换函数及测试。
   - 回归：`cargo test -p mir-asset`、`-p mir-image`、`-p mir-physics`、`cargo test -p miriya-integration-tests`。
4. **PR-4 规范与文档收尾（S1 + S2 + S3 + README §14 更新）**
   - unsafe SAFETY 审计、forbid 补齐、依赖清理、工具链文档修正、README 已知问题（Vulkan VUID、KTX2、§14.2 第 9/11 条）同步更新。
   - 回归：`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --all -- --check`。

## 5. 不在本次范围内的事项

- 不实现物理求解器，不引入外部物理引擎 crate。
- 不新增 DX12/OpenGL/Metal/ash 或第三套图形后端；不扩展 macOS/移动/主机平台。
- 不实现 C#/.NET 托管脚本桥或 `mir-script`/`mir-bindgen`；不填补空壳编辑器/脚本模块。
- 不改变运行时坐标约定（cm、Z-up、左手系）与资产 native 格式版本号；只做健壮性与一致性修复。
- 未在本次审查中做真实窗口/GPU 性能基线复测；PR 验收时按各自环境补记。
- 不解决 `mir-log` doctest 捕获输出模式下偶发失败的既有环境问题（与本次修复无直接关系）。
