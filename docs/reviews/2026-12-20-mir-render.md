# mir-render 代码审查报告

- 日期：2026-12-20
- 范围：`crates/mir-render`（两后端 + 公共层，约 12k 行）
- 档位：独立深审（核心渲染层）
- 性质：只读审查，未修改任何业务代码
- 基线：`68e84d5 添加gpui-kit；移除egui；更新文档`，工作区干净

## 实测证据（真实退出码与范围）

| 命令 | 范围 | 结果 |
|---|---|---|
| `cargo test -p mir-render` | 全 crate 单测 | 95 passed / 0 failed / 1 ignored，exit 0（4.48s；含 headless wgpu 设备路径） |
| `cargo clippy -p mir-render --all-targets -- -D warnings` | 全 crate + tests | exit 0，无告警 |
| `cargo fmt -p mir-render -- --check` | 全 crate | exit 0 |
| `cargo run -- --headless --frames 2 --stats` | 应用 headless | exit 0，后端 `Wgpu`（RTX 3060 / Vulkan 驱动） |
| `cargo run -- --backend=vulkan --frames 90 --stats` | 窗口 + Vulkan 回退 + 校验层 | exit 0，90 帧 55 FPS，但校验层报 `VUID-vkCmdCopyBufferToImage-dstImageLayout-01396: dstImageLayout is VK_IMAGE_LAYOUT_UNDEFINED` |

## 阻塞问题（Must Fix）

1. **`vulkan/texture.rs:303-320` — 纹理上传把图像当 `UNDEFINED` 布局直接 copy**（实机校验层已复现）。`cmd_copy_buffer_to_image(.., vk::ImageLayout::UNDEFINED, ..)` 之前没有 `UNDEFINED → TRANSFER_DST_OPTIMAL` 的 barrier，帧末 barrier 的 `old_layout` 也写成 UNDEFINED。规范要求 dstImageLayout 为 `TRANSFER_DST_OPTIMAL`/`GENERAL`，当前依赖驱动恰好能跑，属未定义行为。
2. **`texture.rs:73-80,144` + `wgpu/resources.rs:267` + `vulkan/texture.rs:257` — `TextureData` 校验可被完全绕过且加法未检查溢出**。字段全 `pub`，可绕过 `new` 直接构造；`mip.offset + mip.length` 未 `checked_add`，`offset = usize::MAX-3, length = 4` 时 debug 溢出 panic、release 回绕通过校验，随后 wgpu 切片 `bytes[usize::MAX-3..0]` panic / Vulkan copy region 越界。`create_mesh` 有消费端 `is_valid()` 复校验（`wgpu/resources.rs:86`、`vulkan/mesh.rs:24`），`create_texture` 没有，两后端口径不一致。
3. **`vulkan/buffer.rs:222-225` + 入队点 `mesh.rs:44` / `material.rs:144` / `texture.rs:349` — 延迟销毁绑错 fence → UAF**。销毁时绑定“下一帧槽位”的 fence，而 flush 发生在该槽位下一帧开头，此时该 fence 信号来自两帧前的旧提交；最近一次提交（另一槽位）可能仍在读写该缓冲/纹理，却被 `destroy_buffer`/`destroy_image` 释放。注释“绑定下一帧 fence 即可覆盖全部更早提交”不成立。
4. **`vulkan/render.rs:86-105,348-350,365-367` — `reset_fences` 之后任一错误提前返回会永久挂起**。begin/compile/end/submit 的 `?` 路径都不 signal fence；两帧后同一槽位 `wait_for_fences(u64::MAX)` 无限阻塞。录制错误（OOM/设备丢失）会从“报错”退化成“卡死”。`OUT_OF_DATE` 分支已特意规避，其余分支没跟上。
5. **`wgpu/surface.rs:16-19` + `surface.rs:69-72` + `wgpu/render.rs:62-66` — 零尺寸初始化后 surface 永远无法配置**。`configure_surface(0, h)` 直接返回且 `config=None`；之后 `resize` 因 `config.clone().ok_or("surface 尚未配置")` 必然失败，窗口恢复非零尺寸时对未配置 surface 调 `get_current_texture`，wgpu 内部 `expect` panic。触发：最小化状态创建窗口或 `--width 0`。
6. **`wgpu/render.rs:70-73` — `Outdated` 分支空转，永不 reconfigure**。`Outdated` 时调用 `self.resize(width,height)`，但尺寸与 `config` 相同时 `resize` 在 `surface.rs:73-75` 提前返回；尺寸变化本已由 `RenderContext::resize` 处理。结果：显示拓扑变化/全屏切换后每帧 `Ok(())`，窗口永久不刷新，`frame_error` 无上报。
7. **`wgpu/render.rs:192-197,258-264` 与 `shaders/post/ssao.slang:34-37` — 背景 alpha 约定冲突，默认演示即可见黑边**。HDR 清屏 alpha 用 `clear_color[3]`（默认 1.0），而 SSAO 约定 `alpha <= 0` 为背景、`alpha = clip.w` 为视深度；背景被当成 1cm 处的几何体参与遮挡判断，物体轮廓出现暗边。代码路径已确认，建议目视复核。

## 重要改进（Should Fix）

### Vulkan 生命周期与同步

- `backend.rs:231-237` 的 `wait_for_gpu` 对 Vulkan 是空操作；`mir-window` 先销毁窗口、`RenderContext` 之后才 Drop，`lib.rs:218` 声明的“窗口必须比 RenderContext 活得更久”实际不成立。
- **交换链不可恢复**：`render.rs:38-41` 重建失败后 `swapchain_outdated` 已清零且 `swapchain=None`，之后每帧 `Ok(())` 永久黑屏；`swapchain.rs:76-100` 失败路径泄漏 swapchain/已建视图；`swapchain.rs:153-161` 中 `create_depth_resources`/`recreate_render_finished` 失败后，`render.rs:357` 的 `render_finished[index]` 仍按旧图像数索引，图像数变多时越界 panic。
- **重建不重查 surface format/present mode**（`swapchain.rs:17-18`、`init.rs:263-266`）：`format_value` 永不更新，`swapchain.rs:158` 的管线重建分支是死代码；换到不同色彩空间的显示器会失败。
- **单张 depth 跨 2 帧在飞无同步**（`vulkan/depth.rs`、`graph.rs:347`、`MAX_FRAMES_IN_FLIGHT=2`）：跨提交WAW/读写无 barrier，syncval 会报 hazard；当前靠驱动串行执行才没炸。

### Vulkan 错误路径泄漏（高频同类）

- `depth.rs:90-93`：image 创建后 `find_memory_type` 失败未销毁 image。
- `buffer.rs:116-127`：map_memory 失败提前返回，staging 缓冲泄漏。
- `allocator.rs:338-342`：新块路径 `allocate_memory` 成功但 `try_alloc` 失败，内存未释放也未入桶。
- `swapchain.rs:76-100`：`get_swapchain_images`/视图创建失败泄漏 swapchain。
- `pipeline.rs:349-353`：`create_graphics_pipelines` 失败丢弃已创建的部分管线。

### 公共契约与两后端一致性

- **材质上限不一致**：`vulkan/material.rs:33-58` 无 `MAX_MATERIALS` 检查；`pipeline.rs:249-254` 描述符池容量 `2+64`，默认材质占 1，第 64 个用户材质必失败；wgpu 侧 `resources.rs:142` 按 64 拒绝。共享契约 `MAX_MATERIALS` 被破坏。
- **静默降级**：Vulkan 的 `set_lights`/`set_shadows`/`set_environment` 全部 no-op（`backend.rs:193-214`），`set_environment` 还返回 `Ok(())` 且把校验错误映射成 `RenderInitError::Wgpu`（`lib.rs:446-453`），调用方无法区分“生效”与“被忽略”。

### RenderGraph 与录制

- `graph.rs:744-770`：首个 `Undefined→DepthAttachment` barrier 的 aspect 取默认 Color（更新在入队之后）。
- 同布局连续写（WAW）不生成 barrier（`bloom_up` 链依赖此路径，目前仅存在于 wgpu dump 侧）。
- 恒执行无关 pass：`graph.rs:437-439` 无条件声明 4 个 shadow pass，`wgpu/render.rs:215-255` 无条件录制，`ShadowData::enabled=false` 时仍每帧多画 4 遍全场景；`wgpu/render.rs:213` 按 pass 名字符串分派且 `_ => {}` 静默跳过，改名即整 pass 无声消失。
- `graph.rs:806-837` 的别名槽每帧推导但只被 dump 消费，测试还断言 RGBA8 与 D32 可共用槽位。

### wgpu 其他真实缺陷

- `render.rs:74-77`：`Lost` 静默 `Ok`。
- `resources.rs:77`：`B10G11R11Ufloat` 被映射成 `Rgb10a2Unorm`，位布局完全不同。
- `init.rs`：`required_limits` 用默认 8192，16K equirect HDR/大贴图会触发 wgpu 校验 panic。
- `surface.rs:189-196` vs `:276`：`allocated_bytes` 对 post UBO 双重扣减。

### 状态语义与测试有效性

- `lib.rs:209-213`：全部后端失败仍 `initialized=true`，`create_mesh` 返回 `NotInitialized`（名不副实）。
- `lib.rs:317` vs `:475`：`resize` 的错误会被下一次成功 `end_frame` 的 `frame_error=None` 覆盖。
- `lib.rs:691-696` 等：无 GPU 时测试直接 `return`，零断言“通过”。
- `Auto` 永远先选 wgpu，**Vulkan 设备路径（分配器/fence/barrier）在默认测试中从不执行**；本机 95 个用例全部走 wgpu。

## 小问题（Nit）

- `lib.rs:463` 注释称“未调用 set_lights 时清空”，实际 `begin_frame` 只清 draws，光源跨帧残留。
- `geometry.rs:104,148` 公共 API 用 `assert!` panic；`frame.rs:208` `view_proj.inverse()` 对退化矩阵在 debug 下可能触发 glam 断言。
- `backend.rs:142-190` 的 `destroy_*` 全部 `let _ =` 丢弃 bool 结果，调试时无反馈。
- `allocator.rs:33,367-386`：`Allocation` 是 `Copy`，`free` 不防重复释放，重复释放会插入重叠空闲区间且被 `saturating_sub` 掩盖。
- `vulkan/debug.rs:51,62-63`、`vulkan/frame.rs:142-150`、`vulkan/material.rs:40-52` 的 unsafe 调用缺 `// SAFETY:`（违反 AGENTS.md 第 8 条）。
- 架构备注（不在本 crate 内）：`mir-asset`（数据层）依赖 `mir-render`（运行时层）仅为取 `MeshData/MaterialData/Vertex`，与 AGENTS.md 第 6 条依赖方向相悖；`mir-core`（基础层）内嵌 `RenderContext` 同理。

## 规则沉淀评估

无需新增规则；AGENTS.md 已有“运行时不以 panic 做控制流”“unsafe 每处 SAFETY”。建议把后者交给 `oil-govern` 做成静态检查（本次发现 3 处漏注释），并考虑补一条通用约定：**GPU 资源创建/销毁的错误分支必须在源头回收已创建对象，延迟销毁只能绑定“入队之后提交”的 fence**——本次 Vulkan 侧两处同类问题（#3、#4）和 5 处泄漏都属这一类。

## 最终结论

**NEEDS_CHANGES**

最高优先修复顺序：#1、#2（可复现的规范违规/panic）→ #3、#4（Vulkan 挂死与 UAF）→ #5、#6（默认后端黑屏/panic）→ #7（默认画面黑边）。Vulkan 是回退路径，但 ADR-0014 要求它“保持可编译、可运行”，不能按死代码处理。

## 未覆盖与风险

- 未逐行目视复核 wgpu 实际渲染输出（#7 为代码推导）。
- 未在 `--backend=vulkan` 下跑资源运行时销毁压测（#3/#4 需专门用例才能触发）。
- 未审 `miriya-app`/`mir-asset` 内部实现。
- 风险：#3 是公共 API 允许的常规销毁时序，应用在渲染后销毁资源即可能读到已释放显存；#4 会把任何 Vulkan 录制错误放大成永久卡死。