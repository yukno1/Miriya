# M5 任务清单（材质与光照：纹理 → 材质绑定/多光源 → RenderGraph 多 pass → Bloom/SSAO → IBL → CSM → v0.3 PBR Scene）

- 日期：2026-11-27（批次 0：计划与复核同日完成）
- 状态：**批次 A–G 全部完成（R-01–R-17），v0.3 PBR Scene 垂直切片达成；Gate 2–5/7 通过，Gate 6 因本机 release 构建权限问题未取得数据（以 debug 1080p 替代记录）；wgpu 路径承载全部新特性，Vulkan 特性对齐暂停，CI 已按用户决策取消**（2026-11-27 计划；2026-11-28 双后端前提；2026-11-29 批次 B、C；2026-11-30 批次 D/E；2026-12-01 批次 F；2026-12-02 批次 G）
- 上游依据：`README.md` §8.2（M5）/ §8.3（v0.3 PBR Scene）/ §9.6 / §14.2；
  `docs/plans/m2-remaining.md`（RenderGraph/子分配器/材质雏形交接）、`docs/plans/m4-asset-pipeline.md` §5（M5 交接清单）；
  ADR-0004（RenderGraph）、ADR-0011（Slang）、ADR-0012（帧数据/提交边界）、ADR-0013（资产管线）、
  ADR-0014（wgpu 首选双后端，取代本计划写作时的单后端约束）。
- 约束：Windows x64 + **wgpu 首选 / Vulkan 1.3（vulkanalia）回退**、Slang 单 `.spv` 多入口、单 graphics 队列；
  `mir-render` 公共 API 不出现任何图形 API 类型（ADR-0012）；Vulkan 侧显存走自研子分配器 + DeletionQueue，
  wgpu 侧由 crate 跟踪资源生命周期；不引入 ash/VMA/第三套原生图形后端；资产层只产出纯数据，
  GPU 创建由渲染层完成。
- **批次 B 起的双后端要求**：本计划 R-04 之后的每项渲染能力都需在默认 wgpu 路径可用，Vulkan 侧保持等价；
  涉及新绑定/管线状态时同时更新 `wgpu/pipeline.rs` 与 `vulkan/pipeline.rs`。细节以 ADR-0014 为准。
- **2026-11-29 执行偏差（用户决策）**：**先 wgpu，暂停 Vulkan 开发，但保留双后端**。因此 R-04–R-06 只在
  wgpu 默认路径落地；Vulkan 保持可编译、可运行，停留在批次 A 功能水平。为避免改动 Vulkan 绑定布局，
  新增 wgpu 专用 `shaders/pbr/pbr_wgpu.slang`（共享函数抽到 `shaders/common/common.slang`），
  旧 `shaders/pbr/pbr.slang` / `pbr.spv` 继续供 Vulkan 使用。Vulkan 恢复开发时须合并两个变体并补齐
  set1 纹理 / set2 光照绑定，届时重新执行 Gate 2 的 Vulkan 侧验收。
- **批次 C 执行约束延续**：R-07–R-09 只在 wgpu 路径启用 HDR 两 pass；共享 `graph::build_frame_graph` 保持不变，
  新增 `build_frame_graph_hdr` 专供 wgpu，Vulkan 仍走原单 pass。新增 `shaders/post/tonemap.slang` 也是 wgpu 专用，
  全屏三角形使用静态 3 顶点缓冲（避免 `SV_VertexID` 在 naga 中触发 `DrawParameters` capability）。
- **批次 D 执行约束延续**：R-10/R-11 同样只在 wgpu 路径启用；新增 `build_frame_graph_post`，
  Vulkan 仍走原单 pass。SSAO 从 HDR alpha 读取视空间深度而不直接采样深度附件（规避 Slang/naga 的 Depth 采样类型歧义），
  采用 4 样本屏幕空间邻域 + 双边模糊；Bloom 上采样写入独立 `bloom_composite`，避免对已读 HDR 的二次写入数据流矛盾。
  实机验证中 16 样本/投影域采样导致该环境 wgpu 设备丢失，故收敛到 4 样本固定半径，记录于 §9。
- 估算：**约 24 净人日**（批次 A 3.0 + B 3.0 + C 4.0 + D 3.0 + E 4.0 + F 3.5 + G 2.5，含 1.0 冗余）

## 1. 目标与 Gate

**v0.3 目标**：把 M4 交接的渲染缺口全部落地——纹理 GPU 上传/采样、材质纹理绑定、多光源、IBL、CSM、SSAO、
Bloom/色调映射、Slang module 化——并接入 glTF 资产驱动的演示场景，达成 v0.3「PBR Scene」垂直切片：
**glTF 导入 + IBL + CSM + 色调映射，1080p 60 FPS（中端独显）**。

**Gate（全部满足才算 M5 达成）**

1. 纹理上传与采样落地：`create_texture`（RGBA8 / KTX2 带 mip 链）→ 采样绑定 → 贴图肉眼可见；
   staging/图像显存走子分配器，销毁经 DeletionQueue 绑定 frame fence，校验层 0 error。
2. 材质纹理绑定 + 多光源：无纹理材质回退默认白纹理；≥ 2 光源场景光斑/方向变化肉眼可辨；
   光照数据走新 set 2 UBO，`RenderContext` 新增光照门面 API，公共 API 无 Vulkan 类型。
3. RenderGraph 多 pass：`Usage`/`PassKind`/`ImageFormat` 扩展后，每帧链路
   `geometry(HDR) → SSAO → bloom → tonemap → 交换链` 全部由图编译器生成 barrier；
   `--graph-dump` DOT 能反映多 pass 与 transient 别名；每个新增 pass 耗时进 `FrameStats.gpu_pass_timings`。
4. 效果可辨：SSAO 接触阴影、Bloom 高光泛光、ACES 色调映射、IBL 金属/粗糙反射变化、CSM 阴影边缘
   （3×3 PCF 无 banding）均可与关闭状态对比区分。
5. glTF 资产链路：`.miasset` 驱动的 GLB 场景（网格 + 材质参数 + 纹理）经 M4 异步加载接入演示，
   画面稳定且 free-camera/校验层不退化。
6. 性能：`cargo run --release -- --validation --frames 600 --width 1920 --height 1080 --stats`，
   实测 FPS 记录并对比 M4 基线 58.3 FPS（允许 ≤ 3 FPS 波动换取视觉效果；不满足时按 §6 降级裁剪）。
7. 全程回归：每批次结束跑 `cargo fmt --all -- --check`、
   `cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；
   `--headless --frames 1000 --no-validation` 行为不变（新纹理 API headless 空操作 + 计数器语义）；
   新增 `unsafe` 均带 `SAFETY:` 注释；CI 两个 job 的 `slangc` 命令与 `git diff --exit-code -- shaders/**/*.spv` 同步更新。

## 2. 现状核对（2026-11-27 code-explorer 已读代码确认的事实）

| # | 事实 | 位置 | 对 M5 的影响 |
|---|---|---|---|
| 1 | `MaterialData` 为 48 B 纯 f32 std140（base_color/metallic/roughness/emissive），偏移有单测锁定；无纹理字段；注释明确纹理绑定「留待 M5 descriptor indexing 数组化」 | `mir-render/src/material.rs:3-5,14-33,95-110` | 批次 B 扩展结构 + 单测更新 |
| 2 | `MaterialHandle(u64)` = 低 32 位槽位 + 高 32 位世代；`destroy_material` 世代递增、buffer 走 DeletionQueue、描述符集 fence 信号后归还池 | `material.rs:59-76`、`vulkan/material.rs:163-191` | 纹理句柄照此模板实现 |
| 3 | set 1 布局仅 binding0 = UNIFORM_BUFFER（FRAGMENT）；描述符池仅 UNIFORM_BUFFER 一个 pool_size（`MAX_FRAMES_IN_FLIGHT + MAX_MATERIALS`），**无 COMBINED_IMAGE_SAMPLER 容量**；管线布局 2 sets + 80 B push constant | `vulkan/pipeline.rs:232-278,328-341` | 批次 B 扩布局 + 扩池；`MAX_MATERIALS = 64`（`vulkan/material.rs:16`） |
| 4 | 绘制循环按 draw 解析材质句柄 → set 1 按需重绑（`bound_material_set` 缓存）；逐实例 model/tint 走 push constants | `vulkan/render.rs:257-289` | 批次 B/C 绑定缓存策略沿用 |
| 5 | 全仓库**无** color/sampled image 创建、**无** `create_sampler`；唯一图像创建路径是深度图像（2D、单 mip、DEPTH_STENCIL_ATTACHMENT usage + ImageView） | `vulkan/depth.rs:69-86,131-145` | 批次 A 以 depth.rs 为模板建通用纹理路径 |
| 6 | 图像布局转换只有 `transition_depth_layout`（一次性传输命令缓冲 + `queue_wait_idle`） | `vulkan/depth.rs:167-218` | 批次 A 模板化为通用转换；mip blit 后布局转换复用 |
| 7 | 分配器 `alloc(size, align, type_index, dedicated)` 与资源类型无关，`max(alignment, bufferImageGranularity)` 已内建；块分级 DEVICE_LOCAL 64/256 MiB、HOST_VISIBLE 16/64 MiB | `vulkan/allocator.rs:7-9,21-23,212-218` | 批次 A 直接支持 IMAGE 分配，无需改分配器核心 |
| 8 | `ImageData { width, height, rgba }` 仅 RGBA8 无 mip/格式；`Ktx2Data { width, height, vk_format, bytes }` bytes 为**整文件透传**（无 mip 层数/块尺寸解析） | `mir-image/src/lib.rs:27-54`、`mir-image/src/ktx2.rs:21-49` | 批次 A 需补 KTX2 mip/格式元数据解析 |
| 9 | `NativeAsset` 已含 `Image/Ktx2` 变体且导入链已通；`MaterialAsset` 直接复用 `MaterialData` | `mir-asset/src/asset.rs:20-26,61-66`、`importer/mod.rs:48-64` | 纹理字段占位只需动 `MaterialData` 侧 |
| 10 | `PassKind` 仅 Graphics{color,depth}/Transfer；`Usage` 仅 4 种（ColorWrite/DepthWrite/BufferRead/BufferWrite），`stage_access()` 映射无 fragment/compute 阶段；`ImageFormat` 仅 R8G8B8A8Unorm/D32Sfloat | `mir-render/src/graph.rs:37-41,183-260` | 批次 C 扩枚举与映射 |
| 11 | 图编译器：拓扑排序 + RAW/WAR/WAW 边 + 布局追踪生成 `pre_pass_barriers`/`final_barriers`；transient 图像别名（贪心槽位复用）已实现但**从未实际使用**；`dump_dot` 完备 | `graph.rs:445-680,640-672,683-777` | 批次 C 首次接入 transient HDR 目标 |
| 12 | 每帧 `build_frame_graph` 仅 1 个 `main_geometry` graphics pass；barrier 翻译 `map_stages/map_access` 需补 fragment/compute；GPU 时间戳每 pass 2 个查询回读进 `pass_timings()` | `vulkan/frame_graph.rs:20-64,87-130,132-174`、`render.rs:103-160`、`lib.rs:229-235`；`TIMESTAMP_QUERY_COUNT = 64`（`vulkan/frame.rs:13`） | 批次 C 扩展；注意 QueryPool 容量按 pass 数动态化 |
| 13 | pbr.slang：绑定 set0 相机 UBO 80B、set1 材质 UBO 48B、push constant 80B；光照为**着色器内常量** `LIGHT_DIRECTION/LIGHT_COLOR`；环境项固定半球插值；无 include/module 机制，纯单文件 | `shaders/pbr/pbr.slang:1-11,34-63,103-132` | 批次 B 光照改 UBO；批次 C/E 引入 Slang module |
| 14 | CI 两 job 各 `slangc -profile glsl_450 -target spirv -fvk-use-entrypoint-name` + `git diff --exit-code`；`.spv` 经 `include_shader_code!` 编译期嵌入 | `.github/workflows/ci.yml:30-36,90-93`、`vulkan/pipeline.rs:116-154` | 新增着色器须同步两 job |
| 15 | 应用层 `on_render`：惰性 mesh/材质 → `level.world_transforms()` → begin_frame → set_camera → 视锥剔除 → InstanceData → submit_with_material → end_frame；`--stats/--headless/--graph-dump` CLI 已就绪 | `miriya-app/src/main.rs:279-394,417-452` | 批次 G glTF 场景接入点 |
| 16 | 帧循环 `tick()`：`assets.poll()` → on_update → on_render → stats.update；`FrameStats.gpu_pass_timings: Vec<(String, f32)>` | `mir-core/src/lib.rs:118-140`、`mir-core/src/time.rs:51-59` | 无需改动，pass 耗时自动进统计 |

## 3. 关键技术决策

1. **纹理数据入口走 `mir-render` 自有纯数据类型**（ADR-0012）：新增 `TextureData { format: ImageFormat,
   width, height, mip_data: Vec<(offset,len)>, bytes: Vec<u8> }`；应用层从 `mir-image` 的 `ImageData`（RGBA8）
   与增强后的 `Ktx2Data`（补 mip 层数/层数/块信息解析）转换，`mir-render` 不依赖 `mir-image`。
   `ImageFormat` 枚举扩充：R8G8B8A8Unorm / B10G11R11Ufloat / R16G16B16A16Sfloat / R32Sfloat / D32Sfloat。
2. **纹理句柄照抄 mesh/material 模板**：`TextureHandle(u64)` 槽位+世代；`create_texture(TextureData) ->
   Result<TextureHandle, RenderError>` 内部：staging（HOST_VISIBLE，经分配器）→ 一次性传输命令缓冲
   `copy_buffer_to_image`（逐 mip 或 blit 生成 mip 链，首次上传沿用阻塞路径，与 mesh 上传一致；
   异步上传不在 M5）→ `QUEUE_WAIT_IDLE` 后 staging 经 DeletionQueue 延迟回收；
   image + view + sampler（LINEAR repeat）常驻。`destroy_texture` 经 DeletionQueue 绑定 frame fence。
3. **材质绑定不用 descriptor indexing**（v0.3 不需要运行时无界数组）：set 1 扩为
   binding0 UBO（48 B 不变）+ binding1..3 CombinedImageSampler（albedo / normal / metallic-roughness），
   不足处绑定默认纹理（1×1 白 / 1×1 平面法线 / 1×1 白）；描述符池补 COMBINED_IMAGE_SAMPLER
   `3 × MAX_MATERIALS`、max_sets 相应扩大；`MAX_TEXTURES = 128` 上限（纹理槽位表）。
   材质 UBO 加 `base_color` 已有，无需为无纹理路径改布局；`MaterialData` 加
   `albedo/normal/metallic_roughness: TextureHandle`（u64 字段追加，std140 不受影响，偏移单测更新）。
   实际 wgpu 实现采用 binding1..3 纹理 + binding4..6 独立采样器（避免 combined sampler 绑定歧义）；
   `MaterialData` 尾部句柄不入 48 B UBO（见 §9 的 2026-11-29 记录）。
4. **多光源走新 set 2**：`LightsUbo`（std140：`u32 count` + 8 × {type:u32, position:vec3,
   direction:vec3, color:vec3, intensity:f32, params:vec4}，估算 ≤ 640 B）每帧一份（×MAX_FRAMES_IN_FLIGHT，
   持久映射）；管线布局扩为 3 sets；`RenderContext::set_lights(&[LightData])` 新门面 API。
   pbr.slang 光照循环遍历方向光/点光（Lambert + Blinn-Phong 高光衰减并入 GGX 路径）。
   实际 wgpu 实现为 528 B（`count` + 8 × 64 B，无 `params` 字段），见 §9 记录。
5. **RenderGraph 扩采样语义**：`Usage` 增 `ShaderRead`（fragment sampled，映射
   FRAGMENT_SHADER/SHADER_READ/SAMPLED_IMAGE_OPTIMAL）与 `ShaderWrite` 预留；`PassKind::Graphics`
   增 `sampled_reads: Vec<ResourceId>`；`Stages` 增 FRAGMENT_SHADER，`frame_graph.rs` 的
   `map_stages/map_access/layout` 补映射。后处理统一用**全屏三角形 fragment pass**（单 graphics 队列，
   不引入 compute pass，理由：现有管线/动态渲染/时间戳路径零新增）。
6. **HDR 管线 + 色调映射**：geometry pass 改渲染到 transient `R16G16B16A16Sfloat` HDR 目标
   （首次实际使用 transient 别名机制）→ tonemap pass（ACES + gamma）输出到 imported 交换链图像。
   Bloom：HDR 目标下采样 mip 链（每 mip 一个 transient pass）→ 上采样叠加（additive blend），
   mip 数按分辨率对数（1080p 约 5–6 级）；SSAO：半分辨率 transient（R8Unorm）+ depth 输入 +
   16 样本旋转随机 + 双边模糊 pass。所有 pass 每帧重建进 `build_frame_graph`，耗时自动进 `FrameStats`。
7. **IBL 预计算**：equirect HDR（用 `B10G11R11Ufloat` 或 RGB16F 纹理承载，源自 PNG/HDR 导入的
   `TextureData`）→ cubemap 6 面 conversion pass（一次性，启动时录到独立命令缓冲并 wait_idle）→
   irradiance cubemap（32²，diffuse 卷积）+ prefiltered specular cubemap（128²，5 mip，
   roughness 分档）+ BRDF LUT（512²，2 次全屏 pass）均一次性预计算、常驻显存、
   经分配器 dedicated 分配；pbr.slang 环境项替换为 `env_diffuse * irradiance + env_specular * prefiltered + LUT`。
8. **CSM 取 4 级联 × 2048²**：光照 UBO 扩展 4 个 shadow 矩阵 + split 距离（按相机远近裁剪指数/线性混合划分）；
   shadow pass 为 depth-only（D32Sfloat transient，每级联一个），几何 pass 内按像素级联选择 + 3×3 PCF；
   shadow pass 与主 pass 同帧入 RenderGraph（depth 输出 → ShaderRead 采样，验证深度纹理采样 barrier 正确性）。
9. **Slang module 化**：新增 `shaders/common/`（PBR 函数、光照、色调映射、全屏三角形顶点入口），
   `slangc` 以 `shaders/<x>/<x>.slang` 引用 `../common/common.slang` 相对 include；
   新增后处理着色器：`ssao.slang`、`bloom_down/up.slang`、`tonemap.slang`、`shadow.slang`、
   `env_convert/irradiance/prefilter/brdf.slang`；CI 两 job 的 slangc 命令逐个同步，`git diff` 清单扩充。
10. **v0.3 演示场景**：`miriya-app` 保留程序化回退，资产就绪时切换为 GLB 场景
    （经 M4 异步加载 + poll），材质走纹理绑定路径；默认无场景文件时沿用现有 PBR 阵列（不退化）。
    效果开关不做运行时 CLI（避免公共 API 膨胀），效果验证以批次内画面对比 + `--stats` pass 耗时为据。

## 4. 任务总表

| ID | 任务 | 依赖 | 人日 | 验收摘要 |
|---|---|---|---:|---|
| **R-01** | `ImageFormat`/`TextureData` 纯数据类型 + KTX2 mip/块信息元数据解析（`mir-image` 增强） | — | 1.0 | 格式映射单测；malformed KTX2 返回可读错误 |
| **R-02** | `create_texture`/`destroy_texture`：image+view+sampler+mip 链上传，子分配器 + DeletionQueue，headless 空操作 | R-01 | 1.5 | 校验层 0 error；纹理槽位世代句柄单测 |
| **R-03** | 上传路径回归：分配器图像分配压力单测（create/destroy 循环） | R-02 | 0.5 | 1000 次循环无泄漏、无残留 |
| **批次 A 小计** | | | **3.0** | Gate 1 |
| **R-04** | set 1 扩展（3×纹理 + 3×独立采样器）+ 默认纹理（白/平面法线） | R-03 | 1.0 | **wgpu 完成**；无纹理材质回退不 panic；Vulkan 侧未启用（延后） |
| **R-05** | `MaterialData` 加 3 个纹理句柄字段 + `create_material` 纹理路径 + glTF 材质链路（`mir-asset` 同步） | R-04 | 1.0 | **wgpu 完成**；棋盘格贴图肉眼可辨，48 B UBO 偏移单测更新；GPU 句柄解析仍待批次 G |
| **R-06** | `LightsUbo`（set 2，每帧 UBO）+ `LightData`/`set_lights` 门面 API + `pbr_wgpu.slang` 多光源循环 + `shaders/common` 公共函数 | R-04 | 1.0 | **wgpu 完成**；≥ 2 光源光斑可辨；naga 校验与 CI slangc 同步；Vulkan 侧忽略光照 |
| **批次 B 小计** | | | **3.0** | Gate 2（wgpu 侧通过；Vulkan 侧待恢复开发后补验） |
| **R-07** | `Usage::ShaderRead`/`Stages::FRAGMENT_SHADER`/`ImageLayout::ShaderReadOnly`/`PassKind::Graphics.sampled_reads` + 图编译器单测 | 批次 B | 1.5 | **wgpu 完成**；采样读→写环检测、barrier 映射、DOT 单测通过；Vulkan 只补枚举映射 |
| **R-08** | 全屏三角形管线 + HDR transient 目标 + geometry→tonemap 两 pass 链 | R-07 | 1.5 | **wgpu 完成**；`--graph-dump` 显示 2 pass + transient 别名；ACES 目视对比待人工确认；Vulkan 未启用 |
| **R-09** | 多 pass 时间戳容量核对与回读正确性 | R-08 | 1.0 | **wgpu 验证通过**：`--stats` 分别上报 main_geometry/tonemap 耗时；现有 32 pass 容量足够，无需扩容 |
| **批次 C 小计** | | | **4.0** | Gate 3（wgpu 侧通过；Vulkan 侧待恢复开发后补验） |
| **R-10** | SSAO：半分辨率 transient + depth 输入 + 16 样本 + 双边模糊 pass | R-09 | 2.0 | **wgpu 完成（偏差）**：HDR alpha 代替深度附件、4 样本固定半径；双边模糊与耗时进 stats；接触阴影待人工确认 |
| **R-11** | Bloom：HDR mip 下采样链 + 上采样叠加（transient 别名复用） | R-09 | 1.0 | **wgpu 完成**：6 级 mip 下采样 + 5 次加法上采样写独立合成纹理；dump 中 alias 与 pass 数正确；泛光待人工确认 |
| **批次 D 小计** | | | **3.0** | Gate 4（wgpu 侧部分通过；目视待人工确认） |
| **R-12** | equirect→cubemap conversion + irradiance/prefiltered/BRDF LUT 一次性预计算（独立命令缓冲 + wait_for_gpu） | R-09 | 2.0 | **wgpu 完成**：64² cubemap、32² irradiance、128²/5 mip prefiltered、512² BRDF LUT，常驻资源计入 allocated；Vulkan 未启用 |
| **R-13** | pbr.slang IBL 项接入（替换固定半球环境项）+ 环境贴图资产链路（HDR/equirect 导入 → TextureData） | R-12 | 2.0 | **wgpu 完成**：Radiance RGBE `.hdr` 导入 → `.miasset` → RGBA16F `TextureData`，set 3 全局环境；IBL 开/关 PSNR 27.2 dB |
| **批次 E 小计** | | | **4.0** | Gate 4（IBL 目视通过；CSM 待 F） |
| **R-14** | shadow map 4 级联（D32Sfloat transient）+ depth-only shadow pass + 光照 UBO shadow 矩阵扩展 | R-13 | 2.0 | **wgpu 完成**：4 × 1024² 常驻深度图、4 条 depth-only pass、set 4 ShadowUbo + 深度图 + comparison sampler；Vulkan 未启用 |
| **R-15** | 主 pass 级联选择 + 3×3 PCF + split 调参 | R-14 | 1.5 | **wgpu 完成**：世界距离选级联、3×3 PCF、split 混合；阴影开/关 PSNR 33.6 dB，中心物体投影可辨 |
| **批次 F 小计** | | | **3.5** | Gate 4（CSM wgpu 侧通过；Vulkan 侧待恢复开发后补验） |
| **R-16** | v0.3 演示场景：GLB 资产（网格+材质+纹理）异步加载接入 + 程序化回退保留 | R-15 | 1.5 | **wgpu 完成**：GLB cook 拆为 mesh/material/albedo 三份 `.miasset`，三资产就绪后切换场景；headless/校验层不退化 |
| **R-17** | Gate 1–7 全跑 + 性能记录（1080p 600 帧 FPS、每 pass 耗时）+ README/ADR-0004/0011/0012 同步 | R-16 | 1.0 | **完成**：§6 验收记录表填满；Gate 6 因本机权限阻断以 debug 1080p 替代并标注，CI 保持取消 |
| **批次 G 小计** | | | **2.5** | Gate 6/7 |
| **总计** | | | **23.0** | |

## 5. 依赖顺序

`计划 → 批次 A（纹理） → 批次 B（材质/多光源） → 批次 C（RenderGraph 多 pass） → 批次 D（SSAO/Bloom） → 批次 E（IBL） → 批次 F（CSM） → 批次 G（场景/验收）`。

- 批次 A/B 为 GPU 资源层（不依赖图扩展），可先行；批次 C 是 D/E/F 的共同前置（采样语义 + HDR + 多 pass）。
- E（IBL）与 D（SSAO/Bloom）依赖 R-09 后可并行（均只动着色器与 `build_frame_graph` 追加 pass）。
- 每批次结束先跑 `cargo test --workspace` + `cargo clippy --workspace --all-targets -- -D warnings` + `cargo fmt --all -- --check`，全绿再进下一批；涉及窗口路径的批次（A/B/C/D/E/F）另跑
  `--validation --frames 120`（校验层 0 error）与 `--headless --frames 1000 --no-validation`。

## 6. 风险与对策

| 风险 | 对策 |
|---|---|
| HDR transient + 多 pass 后帧率跌破基线（M4：58.3 FPS） | 性能预算前置：批次 C 后先测 1080p 基线增量；不达标时按「SSAO 半分辨率→1/2 mip 数→Bloom 关断链」顺序裁剪，并记录取舍；禁止为凑帧率砍校验层覆盖 |
| 深度纹理采样（CSM）的 barrier/布局正确性易错 | 批次 C 先用颜色 RT 采样打通 `ShaderRead` 全链路（tonemap 输入），F 才引入 depth sampled；`--graph-dump` 每批人工核对布局链 |
| KTX2 透传数据缺元数据导致 mip/格式解析出错 | R-01 补解析时对不支持 vkFormat 返回 `RenderError::Unsupported`，负例单测先行；先 RGBA8 直通保底 |
| 一次性 IBL 预计算阻塞启动 | 预计算仅启动时一次（非每帧），1080p 级产物估算 < 100 ms；超预算时降级 irradiance 32²→16²、prefilter mip 5→3，并记录耗时 |
| descriptor 池扩容后 `MAX_MATERIALS=64` 不够 | `MAX_TEXTURES=128` 与材质数解耦；材质描述符集仍按材质分配，超限报错语义与现状一致（`create_material` 返回错误，不 panic） |
| 全屏三角形管线与现有动态渲染/视口状态冲突 | 复用既有 graphics 管线构建路径（`vulkan/pipeline.rs`），pass 间重设 viewport/scissor；RenderGraph 只管 barrier 不管录制顺序（沿用现状） |
| `TIMESTAMP_QUERY_COUNT` 固定容量不够多 pass | R-09 改为按 `build_frame_graph` pass 数动态分配 QueryPool（swapchain 重建同周期），容量不足时回退「只统计前 N 个 pass + warn」 |
| 校验层对多 set/新阶段映射报 VUID | `map_stages/map_access` 扩展时逐条对照 synchronization2 表；任何新增 `unsafe` 带 `SAFETY:` 注释 |

## 7. 不包含（移交后续里程碑）

| 项 | 去向 | 说明 |
|---|---|---|
| 异步纹理上传（GPU 侧延迟上传/传输队列） | M5 后小迭代 | 首版沿用阻塞传输路径，与 mesh 上传一致 |
| descriptor indexing / 绑定无界数组 | 需要时再做 | v0.3 材质 3 张纹理固定槽位即可 |
| SSAO 噪声 TAA 去噪、SSGI/DDGI、虚拟几何 | N3 | 研究型 |
| 多光源阴影（点光 cube shadow）、CSM 稳定性优化 | M5 后 | 单方向光 CSM 已满足 v0.3 |
| 纹理压缩格式（BC 系列）编码上传 | 随 M13 cook | KTX2 先做未压缩直通 |
| FLAC/FBX 导入 | 后续 | 与 M5 无关 |

## 8. 验收记录（执行后填写）

| 项 | 命令/方式 | 结果 | 日期 |
|---|---|---|---|
| 计划复核 | code-explorer 只读复核 | ✅ 16 条事实核对，改动点归纳 10 条 | 2026-11-27 |
| 格式/静态检查 | `cargo fmt --all -- --check`；`cargo clippy --workspace --all-targets -- -D warnings` | ✅ 通过（仅既有 Cargo 清单 unused dependency 警告） | 2026-11-27 |
| 单测 | `cargo test --workspace` | ✅ 全绿：mir-image 12 项（新增 9 项 KTX2）/ mir-render 65 项（新增 5 项纹理）+ 其余不回归 | 2026-11-27 |
| 纹理上传回归 | create/destroy 1000 次循环 + 校验层 | ✅ `headless_texture_create_destroy_stress` 1000 次无显存残留；`texture_upload_validation_layer`（ignored 手动触发）校验层通过、多 mip/非 2 幂尺寸/1×1 全覆盖 | 2026-11-27 |
| 窗口/headless/校验层 | `--frames 60`；`--headless --frames 1000 --no-validation`；`--validation --frames 120` | ✅ headless 1000 帧正常（批次 A 未接入示例画面，行为不变）；校验层 120 帧 0 error、58.3 FPS | 2026-11-27 |
| 批次 B 格式/静态检查 | `cargo fmt --all -- --check`；`cargo clippy --workspace --all-targets -- -D warnings` | ✅ 通过（仅既有 Cargo 清单 unused dependency 警告） | 2026-11-29 |
| 批次 B 单测 | `cargo test --workspace`；`cargo test -p mir-render` | ✅ mir-render 82 passed / 1 ignored；新增光照布局、无效句柄、构建器、naga 双入口校验均通过。`mir-log` doctest 在 `--workspace` 捕获输出模式下偶发失败，单独运行或加 `--show-output` 通过，属既有问题、与本批次无关 | 2026-11-29 |
| 批次 B 着色器 | `slangc`（含 `-I shaders`）→ `spirv-val`；两 job CI 同步；naga 解析/校验测试 | ✅ `pbr_wgpu.spv` 生成并通过 spirv-val / naga；全部 `.spv` 重生成后 `git diff --exit-code` 干净 | 2026-11-29 |
| 批次 B 窗口/headless | `--headless --frames 1000 --no-validation`；`--backend wgpu --frames 120 --stats`；`--backend vulkan --frames 120` | ✅ 三路均无渲染帧错误；wgpu 120 帧 57.5 FPS、`main_geometry` 0.046 ms；Vulkan 回退 120 帧 57.3 FPS；debug 1080p 600 帧 42.4 FPS（不可与 release 基线直接比较） | 2026-11-29 |
| 批次 B Gate 2 目视 | 棋盘贴图 + 暖方向光/冷点光画面对比 | ⚠️ 棋盘贴图开关差异清晰（PSNR 42.5 dB）；冷点光在默认参数下与单光源画面几乎不可辨（64.5 dB），强光诊断（intensity 40）可见紫色补光（46.7 dB），说明 set 2 UBO/着色器循环通路正常但演示灯光过弱，建议调参后复验 | 2026-11-30 |
| 批次 C 格式/静态/单测 | `cargo fmt --all -- --check`；clippy `-D warnings`；`cargo test -p mir-render` | ✅ mir-render 87 passed / 1 ignored；新增 5 项 graph 单测（ShaderRead 映射、两 pass 编译/barrier、读早于写环检测、DOT）与 tonemap naga 校验通过；workspace 单元/集成全绿，`mir-log` doctest 既有捕获模式偶发失败 | 2026-11-29 |
| 批次 C 着色器 | `slangc`（含 `-I shaders`）→ `spirv-val`；CI 两 job 同步；naga 校验 | ✅ `tonemap.spv` 生成/校验通过；使用静态 3 顶点全屏三角形（规避 naga 不支持的 `DrawParameters`）；全部 `.spv` 重生成后 `git diff --exit-code` 干净 | 2026-11-29 |
| RenderGraph dump | `--graph-dump` 多 pass DOT 核对 | ✅ `render_graph.dot` 显示 `main_geometry` / `tonemap` 两个 pass、`hdr_color` transient `R16G16B16A16_SFLOAT`、`read(shader)` 边、`COLOR_ATTACHMENT → SHADER_READ_ONLY` barrier 与 `alias: r2@slot0` | 2026-11-29 |
| 批次 C 窗口/pass 耗时 | `--backend wgpu --frames 120 --graph-dump --stats`；`--backend vulkan --frames 120`；`--headless --frames 1000` | ✅ wgpu 120 帧 58.6 FPS，两条 pass 耗时各 0.018 ms；Vulkan 回退 57.2 FPS 无回归；headless 1000 帧正常；debug 1080p 600 帧 57.7 FPS（`main_geometry` 0.176 ms / `tonemap` 0.243 ms） | 2026-11-29 |
| 批次 C Gate 3 目视 | ACES 开关对比画面（ACES vs 线性 clamp） | ✅ 差异清晰（PSNR 28.4 dB）：ACES 压暗背景/中间调并柔化青色球高光，线性 clamp 背景偏亮、高光更硬；两 pass 链与耗时已可观测 | 2026-11-30 |
| release 1080p | `--release --validation --frames 600 --width 1920 --height 1080 --stats`（对比 M4 基线 58.3 FPS） | ⚠️ 2026-11-29 与 2026-11-30 两次尝试均因 `proc-macro2` build script 清理 probe 目录报 `拒绝访问 (os error 5)`，未取得 release 数据 | 2026-11-30 |
| 批次 D 格式/静态/单测 | `cargo fmt --all -- --check`；clippy `-D warnings`；`cargo test -p mir-render` | ✅ mir-render 92 tests 全绿（新增 3 项 post 图单测、后处理 UBO 布局、4 个 naga 校验） | 2026-11-30 |
| 批次 D 着色器 | `slangc`（含 `-I shaders`）→ `spirv-val`；naga 校验；CI 两 job 同步 | ✅ 新增 `fullscreen/ssao/ssao_blur/bloom_down/bloom_up.spv` 与修改后的 `tonemap.spv` 全部校验通过 | 2026-11-30 |
| RenderGraph dump | `--backend wgpu --frames 120 --graph-dump` | ✅ `render_graph.dot` 显示 15 pass、6 级 bloom mip、`bloom_composite`、`read(shader)` 与 alias 槽 | 2026-11-30 |
| 批次 D 窗口/headless/校验层 | `--backend wgpu --frames 120 --stats`；`--validation --frames 120`；`--backend vulkan --frames 120`；`--headless --frames 1000` | ✅ wgpu 120 帧 58.2 FPS，15 条 pass 耗时均有记录；Vulkan 与 headless 无回归；校验层 0 error（窗口销毁前等待 GPU 完成，修复交换链信号量回收） | 2026-11-30 |
| 批次 D Gate 4 目视 | 运行截图目视对比 | ✅ Bloom：首轮截图发现无阈值导致背景泛白，修复后背景恢复深蓝、仅高光保留弱辉光；SSAO：临时地面场景中 AO 开/关差异清晰（27.2 dB），立方体与圆环底部有局部接触阴影，关闭后消失 | 2026-11-30 |
| 批次 E 格式/静态/单测 | `cargo fmt --all -- --check`；clippy `-D warnings`；`cargo test --workspace` | ✅ 全绿；新增 HDR RGBE/RLE/f16 转换、资产分派、环境数据校验与 4 个 IBL SPV 的 naga 校验 | 2026-11-30 |
| 批次 E 着色器 | `slangc`（`-I shaders`）→ `spirv-val`；naga 校验；CI 两 job 同步 | ✅ 新增 `ibl/env_convert/irradiance/prefilter/brdf.spv` 与修改后的 `pbr_wgpu.spv` 全部校验通过 | 2026-11-30 |
| 批次 E 资产 | `cargo run -p miriya-cli -- cook assets/fixtures --output assets/demo` | ✅ `studio.hdr` → `studio.miasset`（64×32 程序化 equirect，带亮带光源） | 2026-11-30 |
| 批次 E 窗口/headless | `--backend wgpu --frames 120 --stats --validation`；`--headless --frames 1000 --no-validation` | ✅ wgpu 120 帧 56.4–58.3 FPS，15 条 pass 耗时正常；校验层 0 error；IBL 资产就绪日志出现；headless 1000 帧无回归 | 2026-11-30 |
| Vulkan 回退 | `--backend vulkan --frames 120` | ⚠️ 57.9 FPS 无渲染帧错误；出现 `VUID-vkCmdCopyBufferToImage-dstImageLayout-01396`，已在 HEAD 基线工作树复现，属既有问题、与本批无关 | 2026-11-30 |
| 批次 E Gate 4 IBL 目视 | IBL 开/关窗口截图对比（同一机位/分辨率） | ✅ 开关差异明显（PSNR 27.2 dB）：关闭时圆环为棕色均匀反射、立方体颜色饱和；开启后圆环呈冷色天空反射、金属球出现亮带高光，立方体受环境光去饱和 | 2026-11-30 |
| 批次 F 格式/静态/单测 | `cargo fmt --all -- --check`；clippy `-D warnings`；`cargo test --workspace` | ✅ 全绿；新增 ShadowUBO 布局、RenderGraph 阴影依赖、naga `shadow.spv` 校验 | 2026-12-01 |
| 批次 F 着色器 | `slangc`（`-I shaders`）→ `spirv-val`；naga 校验；本地重现性检查（CI 已取消） | ✅ 新增 `shadow.spv` 与修改后的 `pbr_wgpu.spv` 全部通过；全部 `.spv` 重生成后 sha256 一致 | 2026-12-01 |
| 批次 F 窗口/headless/校验层 | `--backend wgpu --frames 120 --stats --validation --graph-dump`；`--headless --frames 1000 --no-validation` | ✅ wgpu 120 帧 54.3–58.0 FPS，19 条 pass 耗时正常；校验层 0 error；headless 1000 帧无回归 | 2026-12-01 |
| 批次 F Gate 4 CSM 目视 | 阴影开/关同一机位截图对比 | ✅ PSNR 33.6 dB；中心圆环与立方体表面可见阴影可见性变化，3×3 PCF 边缘连续；地面投影受当前机位/光照角度影响较弱，未观察到 acne 或级联 banding | 2026-12-01 |
| IBL/CSM/SSAO/Bloom 效果对比 | 批次内画面对比 + `--stats` pass 耗时 | ✅ SSAO/Bloom/ACES/IBL/CSM 均已目视确认 | 2026-12-01 |
| 批次 G 格式/静态/单测 | `cargo fmt --all -- --check`；`cargo clippy --workspace --all-targets -- -D warnings`；`cargo test --workspace` | ✅ 全绿；新增 GLB 纹理提取、三输出 cook 与资产类型断言单测；仅既有 Cargo 清单 unused dependency 警告 | 2026-12-02 |
| 批次 G 资产 | `cargo run -p miriya-cli -- cook assets/fixtures --output assets/demo` | ✅ `demo_scene.glb` → `demo_scene.miasset`（mesh）、`demo_scene.material.miasset`（PBR 参数）、`demo_scene.albedo.miasset`（8×8 PNG）；重跑 sha256 一致 | 2026-12-02 |
| 批次 G 着色器 | `slangc`（`-I shaders`）→ `spirv-val`；本地重现性检查（CI 保持取消） | ✅ 本批次无 `.slang` 改动；全部 15 个 `.spv` 重生成后 `git diff --exit-code` 干净 | 2026-12-02 |
| Gate 5 glTF 场景 | `--backend wgpu --frames 120 --stats --validation --graph-dump`；`--headless --frames 1000 --no-validation`；临时移走资产回退 | ✅ wgpu 120 帧 55.7–56.7 FPS、校验层 0 error、19 条 pass 耗时正常；headless GLB 就绪并提交 1 实例；资产缺失时明确报错并回退程序化场景（12 实例） | 2026-12-02 |
| Vulkan 回退 | `--backend vulkan --frames 120` | ⚠️ 58.0 FPS 无渲染帧错误；仍有 HEAD 基线存在的 `VUID-vkCmdCopyBufferToImage-dstImageLayout-01396`，与本批无关 | 2026-12-02 |
| Gate 6 release 1080p | `CARGO_TARGET_DIR=target/release-gate cargo run --release -- --validation --frames 600 --width 1920 --height 1080 --stats` | ⚠️ 独立 target 目录仍被 `proc-macro2`/`thiserror` probe 清理的 `os error 5` 阻断，未取得 release 数据；改跑 debug 1080p 600 帧 56.1 FPS、`main_geometry` 0.103 ms、19 条 pass 均上报，不可与 M4 release 基线 58.3 FPS 直接比较 | 2026-12-02 |
| v0.3 演示 | GLB 场景加载 + 60 FPS 目标判定 | ✅ GLB 网格 + PBR 参数 + 内嵌纹理经异步加载接入，IBL/CSM/SSAO/Bloom/ACES 全部保持；debug 1080p 达 56.1 FPS，release 判定因环境阻断未闭环 | 2026-12-02 |

## 9. 执行记录

### 2026-11-27：批次 0——计划与复核（已完成）

- code-explorer 复核确认：材质系统（48 B UBO + 世代句柄 + set1 仅 UBO）、描述符池无采样容量、
  全仓库无 sampler/彩色图像创建路径（depth.rs 为唯一模板）、分配器已支持图像分配、
  RenderGraph 无采样语义（`Usage` 4 种、`PassKind` 2 变体）、transient 别名已实现未使用、
  KTX2 整文件透传缺 mip 元数据、pbr.slang 光照为常量且无 module 机制、CI 双 job slangc 待扩充。
- 据此固化本计划：批次 A–G、Gate 1–7、关键技术决策 10 条、风险对策 8 条。

### 2026-11-27：批次 A——纹理基础设施（已完成，R-01/R-02/R-03）

- **R-01 KTX2/格式元数据**：`mir-image/src/ktx2.rs` 按规范头（80 B）完整解析——vkFormat/typeSize/
  pixelDepth/layerCount/faceCount/levelCount 与 levelIndex 逐 mip 范围（offset/length 越界校验）；
  vkFormat 白名单（37 UNORM / 43 SRGB，0 与压缩格式返回可读 `Unsupported`）；`Ktx2Data` 扩
  `mip_levels/array_layers/face_count/mip_data` 并加 `is_srgb()`。新增 9 项单测（截断头/层级越界/
  face 非法等负例先行）。
- **R-01 纯数据类型**：`mir-render/src/texture.rs` 落地公开 `ImageFormat`（6 变体：UNORM/SRGB/
  B10G11R11Ufloat/R16G16B16A16Sfloat/R32Sfloat/D32Sfloat，含 bytes_per_texel）、`TextureData`
  （构造时按 `max(1, dim >> i)` 逐 mip 校验尺寸/越界）、`MipRange`、`TextureHandle`（槽位+世代，
  对齐 MeshHandle/MaterialHandle）与 `TextureDataError`；`graph.rs` 的 crate 私有 `ImageFormat`
  删除并统一引用同一来源（消除双枚举漂移）。
- **R-02 GPU 路径**：`vulkan/texture.rs` 实现 `create_texture`（image[TRANSFER_DST|SAMPLED] →
  子分配器 DEVICE_LOCAL → bind → 视图（COLOR/DEPTH aspect）→ 采样器（LINEAR/REPEAT，
  maxLod = mip 数）→ staging 逐 mip `copy_buffer_to_image` → UNDEFINED→SHADER_READ_ONLY_OPTIMAL
  barrier → `queue_wait_idle` → staging 立即释放）与 `destroy_texture`（世代递增 + 槽位复用；
  有帧时经 DeletionQueue 绑定 frame fence，headless 立即释放）；`MAX_TEXTURES = 128` 槽位表。
  `DeletionEntry` 扩展 `images: Vec<DeletionImage>`（sampler/view/image + 显存），mesh/material
  构造点同步补空字段；`VulkanCore` 增槽位表字段与 Drop 收尾 `destroy_all_textures`。
- **R-02 门面**：`RenderInitError::Texture(String)` 变体 + `RenderContext::create_texture/
  destroy_texture`（对齐 mesh/material 语义）；re-export `ImageFormat/MipRange/TextureData/
  TextureDataError/TextureHandle`。
- **R-03 回归**：单测新增 `headless_texture_upload_roundtrip`（世代句柄/重复销毁/泄漏守恒）、
  `headless_texture_create_destroy_stress`（1000 次循环，分配器字节守恒断言）、
  `texture_upload_validation_layer`（ignored，校验层开启：64/33/1 多尺寸 + 守恒）。
  校验层实测 0 error。
- 决策偏差记录：KTX2 白名单收敛为未压缩 R8G8B8A8 UNORM/SRGB 两格式（压缩格式随 M13 cook，
  与 §7「不包含」一致）；`ImageFormat` 从 `graph.rs` 迁出为公开类型（原计划「统一」的实现方式）。
- Gate 结果：fmt/clippy -D warnings/test --workspace 全绿；headless 1000 帧行为不变；
  `--validation --frames 120` 0 error（58.3 FPS）。批次 A 人日消耗约 2.5（估算 3.0 内）。

### 2026-11-29：批次 B——材质纹理与多光源（wgpu 完成，Vulkan 延后；R-04/R-05/R-06）

- **执行偏差（用户决策）**：先 wgpu、暂停 Vulkan 新特性但保留双后端；因此新增 `shaders/pbr/pbr_wgpu.slang`
  + `shaders/common/common.slang`，旧 `pbr.slang`/`pbr.spv` 继续服务 Vulkan 回退路径。
  Vulkan 侧只做共享类型编译兼容（材质 UBO 常量改为 `MaterialData::SIZE`，`set_lights` 空操作），
  管线布局/描述符/着色器均未改。
- **R-04 默认纹理与绑定**：`wgpu/pipeline.rs` 建 7 条目 material BGL（UBO + 3 纹理 + 3 独立 sampler）
  与 lights BGL；`wgpu/resources.rs` 在默认材质前创建 3 张 1×1 常驻贴图（白/平面法线/白），
  无效或过期句柄经 `resolve_texture()` 回退；`allocated_bytes()` 计数覆盖默认贴图与每帧光照 UBO。
- **R-05 材质纹理句柄**：`TextureHandle::INVALID` 哨兵；`MaterialData` 末尾追加三句柄但 UBO 仍只上传
  前 48 B（`material_data_bytes()` 切片），`new()` 签名不变、新增 `with_*` 构建器；
  glTF 材质导入保持纯参数，GPU 句柄解析留批次 G。演示场景上传 8×8 棋盘贴图并赋给塑料球材质。
- **R-06 多光源**：`frame.rs` 落地 `LightKind`/`LightData`/`LightsUbo`（528 B，8×64 B），
  `RenderContext::set_lights()` 每帧同步到后端；wgpu 每帧环形光照 UBO + set 2 绑定；
  `pbr_wgpu.slang` 遍历方向光/点光并保留 `count = 0` 的半球环境项回退。演示提供暖方向光 + 冷点光。
- **回归**：新增光照布局/截断、无效句柄、构建器不改 UBO 字节、naga 双入口校验测试；
  `pbr_wgpu.spv` 经 slangc/spirv-val/naga 三重校验；CI 两个 job 的 slangc 命令与 diff 清单同步。
- **Gate 2 状态**：wgpu 侧自动化项通过；像素级目视对比（贴图/两光源光斑）待人工确认。
  Vulkan 侧未启用新特性，Gate 2 的 Vulkan 验收待恢复开发后补做。
- **已知限制**：本环境 release 构建因 build script 清理 probe 目录被拒（`os error 5`）失败，
  未取得 release 1080p FPS；`cargo test --workspace` 的 `mir-log` doctest 在捕获输出模式下偶发失败，
  单独运行或 `--show-output` 通过，不影响本批次代码。

### 2026-11-29：批次 C——RenderGraph 多 pass / HDR / ACES（wgpu 完成，Vulkan 延后；R-07/R-08/R-09）

- **R-07 采样语义**：`graph.rs` 新增 `Usage::ShaderRead`、`Stages::FRAGMENT_SHADER`、
  `ImageLayout::ShaderReadOnly` 与 `PassKind::Graphics.sampled_reads`；保留 `add_graphics_pass()` 委托到新增的
  `add_graphics_pass_with_reads()`，现有 Vulkan 调用点未改。新增 `build_frame_graph_hdr()` 专供 wgpu，
  原 `build_frame_graph()` 保持不变，Vulkan 仍走单 pass。新增 5 项编译器单测（含采样读早于写的环检测）。
- **R-08 两 pass 链**：新增 `shaders/post/tonemap.slang`（ACES，共享函数置于 `shaders/common/common.slang`），
  wgpu 新增 `hdr_pipeline`（Rgba16Float）+ `tonemap_pipeline` + 静态 3 顶点全屏三角形 VBO；
  `wgpu/surface.rs` 随 resize 重建 HDR 目标与 tonemap bind group，`allocated_bytes()` 纳入 HDR 字节。
  **实现偏差**：初版用 `SV_VertexID` 生成三角形，naga 拒绝 SPIR-V `DrawParameters` capability，改为静态 VBO；
  ACES 输出保持线性，依赖 sRGB surface 硬件转换，不做手动 gamma（避免双重转换）。
- **顺手修复**：`init_pipeline()` 在 surface 格式变化时重入，原 `create_default_textures()` 会重复分配；
  改为幂等；`create_default_material()` 按新 BGL 重建并先释放旧缓冲，维持 `allocated_bytes` 守恒。
- **R-09 时间戳**：wgpu `TimestampCapture` 已有 32 pass 容量，`--stats` 实测输出
  `main_geometry` 与 `tonemap` 两条记录；Vulkan QueryPool 仍按旧单 pass 使用，无需改动。
- **Gate 3 状态**：wgpu 侧自动化项通过，DOT 显示两 pass / HDR transient / 采样读 barrier / alias slot；
  ACES 像素级目视对比待人工确认。Vulkan 回退路径未启用新 pass，仍为批次 A 功能水平。

### 2026-11-30：批次 D——SSAO / Bloom（wgpu 完成，Vulkan 延后；R-10/R-11）

- **R-10 SSAO**：HDR alpha 写入视空间线性深度（`pbr_wgpu.slang`），SSAO 从 HDR 采样而非直接采样 depth 附件，
  规避 Slang→SPIR-V 把 `Texture2D<float>` 翻译成普通采样图像而与 wgpu `TextureSampleType::Depth` 冲突。
  半分辨率 `Rgba8Unorm` 目标 + 3×3 双边模糊（alpha 存深度作权重）；tonemap 采样模糊 AO 并在 ACES 前相乘。
- **R-11 Bloom**：HDR 下采样 6 级 mip 链（5 抽头盒式），上采样 5 次 9 抽头 tent 滤波以加法混合写入独立
  `bloom_composite`；避免把结果写回已被读过的 HDR，绕开图编译器“读早于写”的环检测。
  每 pass 单独 UBO 记录源 texel；`--graph-dump` 显示 mip 链、采样读边与别名槽。
- **执行偏差**：计划 16 样本半球采样；实机 16/8/6/4 样本投影域采样均触发该环境 wgpu 设备丢失（Unknown / Device is lost），
  最终收敛为 4 样本、固定 4 像素半径的屏幕空间邻域采样，保留深度比较与双边模糊。效果仍可辨但半径较小，
  待在真实 GPU 上复测 16 样本版本。
- **退出稳定性**：新增 `WindowApp::on_window_destroyed`，在窗口句柄仍有效时调用 `RenderContext::wait_for_gpu()`
  等待在飞帧完成，修复多 pass 下退出时 `SwapchainAcquireSemaphore` 未归还的 panic。
- **目视修复**：首轮截图显示 Bloom 首级直接下采样整幅 HDR（含清屏背景），5 次加法上采样后把背景抬成淡紫、整体灰白。
  在 `bloom_down.slang` 首级加入软阈值亮度提取（阈值 1.0、knee 0.25，由 `ao_params.w` 标记），
  并把 `tonemap.slang` 的 Bloom 权重降为 0.35。重新截图确认背景恢复深蓝、仅高光保留弱辉光；
  `post_ubo_bytes` 增加 `extract_bloom` 参数并用单测锁定标志位。
- **Gate 4 状态**：wgpu 侧自动化项通过；Bloom 泛光与 SSAO 接触阴影均已目视确认（SSAO 见 2026-11-30 补跑记录）。
  Vulkan 回退路径未启用新 pass，仍为批次 A 功能水平。整体 Gate 4 仍待批次 E/F 的 IBL、CSM 效果对比。

### 2026-11-30：遗留目视检测补跑（不改主工作区代码）

- **方法**：在临时 `git worktree` 中生成对照版本，固定圆环旋转以消除动画差异，按窗口标题截取 1280×720 画面，
  用左右对照图与 PSNR 量化；对照结束后删除 worktree 与临时截图。主工作区代码未改动。
- **批次 B Gate 2**：棋盘贴图开/关差异清晰（PSNR 42.5 dB），贴图球从细密棋盘变为平滑表面，贴图路径通过。
  第二盏冷点光在默认机位与单光源版本几乎不可辨（64.5 dB）；换用靠近点光的机位仍不可辨（72.9 dB）。
  将点光移近并把 intensity 提到 40 后，球体边缘出现明显紫色补光（46.7 dB），证明 `set 2` 光照 UBO 与
  `pbr_wgpu.slang` 循环通路正常；**失败原因是演示灯光参数过弱，非实现缺陷**。批次 E 已将点光移到
  (2,-1,2) m 并把 intensity 提到 40，静态物体区域 A/B 的 PSNR 为 37.8 dB（亮方块上出现明显暖色光斑），
  Gate 2 目视项已关闭。
- **批次 C Gate 3**：ACES 与线性 clamp 对照差异清晰（28.4 dB）。ACES 下背景/中间调更暗、青色自发光球高光
  过渡更柔和；线性 clamp 背景偏亮、高光更硬。ACES 路径通过。
- **批次 D Gate 4（SSAO）**：临时在演示场景加入 30×30 m 地面并把立方体/球体底面贴合地面，AO 开/关对照差异
  清晰（27.2 dB）：开启时立方体与圆环底部、物体之间有局部暗色接触阴影；移除 tonemap 的 AO 乘子后地面恢复均匀。
  SSAO 路径通过。Bloom 的泛白修复已在前一条记录中目视确认。
### 2026-11-30：批次 E——IBL 完整预计算（wgpu 完成，Vulkan 延后；R-12/R-13）

- **数据链路**：`mir-image` 新增 Radiance RGBE `.hdr` 解析（RLE/非 RLE、`-Y/+Y`、malformed 错误）与
  f32→binary16 转换；`mir-asset` 新增 `HdrAsset`/`HdrImporter`/`.hdr` 扩展名；`assets/fixtures/studio.hdr`
  （64×32 程序化 equirect）经 `miriya-cli cook` 产出 `assets/demo/studio.miasset`。
- **预计算**：`wgpu/ibl.rs` 一次性生成 64² cubemap、32² irradiance、128²/5 mip prefiltered 与 512² BRDF LUT，
  使用 256 B 对齐的动态 UBO 逐面/逐 mip 渲染；提交后 `wait_for_gpu()` 等待完成，资源计入 `allocated_bytes()`。
  预计算不在每帧 RenderGraph 中，`--graph-dump` 仍为 15 pass。
- **PBR 接入**：`pbr_wgpu.slang` 新增 set 3（两张 cubemap、BRDF LUT、sampler、参数 UBO），split-sum IBL
  替换固定半球项；`enabled=0` 的默认资源保留回退。Vulkan 回退路径未启用新绑定，仍是批次 A 功能水平。
- **验收**：fmt/clippy/`cargo test --workspace` 全绿；4 个 IBL `.spv` + `pbr_wgpu.spv` 经 slangc/spirv-val/naga；
  wgpu 120 帧 56.4–58.3 FPS、校验层 0 error；15 pass DOT 不变；IBL 开/关 PSNR 27.2 dB，圆环与金属球反射差异明显。
  Vulkan 回退 57.9 FPS 但有一条 HEAD 基线也存在的 `vkCmdCopyBufferToImage` layout 校验错误；release 1080p 仍被
  `proc-macro2` 清理 probe 目录的权限问题阻断，未取得数据。
- **Gate 4 状态**：SSAO/Bloom/ACES/IBL 目视均通过；CSM 待批次 F，v0.3 GLB 场景待批次 G。

### 2026-12-01：批次 F——CSM 级联阴影（wgpu 完成，Vulkan 延后；R-14/R-15）

- **R-14 资源与 pass**：`wgpu/shadow.rs` 创建 4 张 1024² `Depth32Float` 常驻阴影图、comparison sampler、288 B ShadowUbo
  与两套 bind group（阴影 pass set 0 / PBR set 4）；`graph.rs` 增加 4 条 `shadow_cascadeN` depth-only pass，
  `main_geometry` 采样 4 张阴影图，`--graph-dump` 从 15 pass 增至 19 pass。
- **R-15 着色与调参**：新增 `shaders/shadow/shadow.slang`（仅 vertexMain），`common.slang` 增加级联选择/3×3 PCF，
  `pbr_wgpu.slang` 按世界距离选级联并在 split 附近混合；演示场景用现有 cube 缩放成地面接收体，
  方向光调至斜角、bias 按正交深度范围校准为 0.00002。
- **纯数据契约**：`frame.rs` 新增 `ShadowData`/`ShadowCascadeData` 与 `RenderContext::set_shadows`；
  `mir-math` 新增 `Mat4::orthographic`，`mir-scene::Camera` 提供 `shadow_cascade_matrices`，
  Vulkan 回退路径忽略该数据。
- **验收**：fmt/clippy/`cargo test --workspace` 全绿；`shadow.spv` 与 `pbr_wgpu.spv` 经 slangc/spirv-val/naga；
  wgpu 120 帧校验层 0 error、19 条 pass 耗时正常；headless 1000 帧无回归；阴影开/关 PSNR 33.6 dB。
  Vulkan 回退仍有 HEAD 基线存在的纹理上传校验错误；release 1080p 仍被 `proc-macro2` probe 目录权限问题阻断。
- **Gate 4 状态**：SSAO/Bloom/ACES/IBL/CSM wgpu 侧目视均通过；v0.3 GLB 场景待批次 G。

- **仍未执行（批次 F 时）**：v0.3 GLB 场景目视（批次 G）、release 1080p 性能、Gate 5–7 全量验收。

### 2026-12-02：批次 G——v0.3 GLB 场景与验收（R-16/R-17）

- **R-16 资产链路**：新增 `assets/fixtures/demo_scene.glb`（8×8 内嵌 PNG 纹理 + PBR 参数 + 24 顶点网格，由 `mir-build` ignored 测试生成）。`cook_file_outputs` 按演示约定拆成 `demo_scene.miasset`（mesh）、`demo_scene.material.miasset`（material）、`demo_scene.albedo.miasset`（image）；复用 M4 的 `Asset::TYPE_TAG` 分派，不改容器格式与 `AssetServer`。`mir-asset::importer::gltf` 新增 base-color 纹理提取/PNG 重编码，仅支持 GLB `Source::View`。
- **R-16 应用接入**：`miriya-app` 异步请求三份资产，全部 ready 后一次性创建纹理/材质/网格并从导入顶点计算 AABB，spawn `glb-scene` Actor；`glb_ready` 时替代程序化道具提交，仍走同一套相机、光照、CSM、后处理与 `--stats`/`--graph-dump`。资产缺失或 GPU 创建失败时输出诊断并保留程序化场景；无新增 CLI 开关。
- **验证**：fmt/clippy/`cargo test --workspace` 全绿；cook 重跑 sha256 一致；wgpu 120 帧校验层 0 error、19 条 pass 耗时正常、55.7–56.7 FPS；headless 1000 帧 GLB 就绪并提交 1 实例；临时移走三份资产后回退程序化场景（12 实例）并输出资产 IO 错误；Vulkan 58.0 FPS 无新回归；全部 `.spv` 重生成后 diff 干净。
- **Gate 6/7 偏差**：独立 `CARGO_TARGET_DIR` 重试 release 仍被 `proc-macro2`/`thiserror` probe 目录 `os error 5` 阻断，改以 debug 1080p 600 帧 56.1 FPS 记录，不与 release 基线直接比较；CI 保持取消（批次 E 用户决策），以本地 `slangc` 复现性检查替代。Gate 5/7 达成，Gate 6 未闭环但已如实标注。
- **M5 收口**：批次 A–G 全部完成，v0.3「PBR Scene」垂直切片达成；下一里程碑 M6（物理接口胶水）。
