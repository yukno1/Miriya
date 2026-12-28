# ADR 0016：脚本 ABI 与版本策略

- 日期：2026-12-28
- 状态：Accepted（2026-12-28 批次 0 PoC 实测后定稿）
- 关联：ADR 0006（C# 脚本运行时）、`README.md` §8.2 / §9.13 / §10.6、`docs/plans/m8-csharp-runtime.md`

## 背景

ADR-0006 确立了 C# 是唯一玩法脚本语言、通过 `hostfxr` 进程内托管、以版本化 C ABI 为唯一边界等原则，
但没有定义 ABI 的具体契约：函数表布局与握手、版本兼容规则、64 位句柄编码、错误码分段、字符串/缓冲区
所有权、函数表演进规则，以及 `nethost`/`hostfxr` 的加载与卸载边界。M8 开工前必须先定稿这些实现契约，
使 `mir-script`、`mir-bindgen` 与 `managed/Miriya.Runtime` 同源生成、可独立演进。

## 决策

1. **单一来源**：`crates/mir-script/abi/abi.toml` 是唯一 ABI 契约，声明 `abi_version`、结构体
   `size/align`、函数表槽位与签名、错误码分段、句柄与字符串规则。`mir-bindgen` 从该文件生成 C#
   `Miriya.Runtime/Bindings.cs` 与 Rust `crates/mir-script/src/generated_abi.rs`；禁止手写第二份契约，
   生成物由 `cargo run -p mir-bindgen -- --check` 做字节比较并纳入门禁。
2. **版本握手**：`ScriptApi`（Rust `#[repr(C)]` 函数指针表）首字段为 `abi_version: u32` 与
   `size: u32`，其后保留 `reserved: u32`（0）。主版本不同直接拒绝启动；同主版本下按 `size` 向后兼容，
   只允许在尾部追加槽位。握手失败时不得进入任何托管入口；C# 侧校验 `abi_version` 与已知槽位数后才
   允许调用函数表中的指针。
3. **句柄编码**：跨边界对象（`Pawn`/`PlayerController`/脚本实例/其他未来对象）统一使用不透明 `u64`：
   `u64 = slot:u32 | generation:u32`（低位 slot，高位 generation；必要时预留高位类型标签作为演进位，
   M8 不启用）。Rust 的 `HandleTable` 维护 `slot→(generation,value)`，每次调用先校验世代，失效返回
   `HandleStale` 错误码；禁止把 Rust 指针/引用伪装为 `u64`。C# 侧用 `SafeHandle` 包裹对象句柄，
   不缓存裸值，`SafeHandle` 只包对象句柄、不包函数表。
4. **错误码分段**：`1xxx` 参数/句柄（InvalidArgument/HandleStale/HandleInvalid），`2xxx` 状态/生命周期
   （NotInitialized/InvalidState/Stopped），`3xxx` 托管异常（ManagedException/ManagedEntryMissing），
   `4xxx` 版本/加载（AbiVersionMismatch/AbiSizeMismatch/HostfxrUnavailable/RuntimeInitFailed/
   AssemblyLoadFailed/EntryPointNotFound），`9xxx` 未知/内部错误。Rust 侧 `ScriptError`（`thiserror`）
   与 C# 侧错误码枚举由生成器同源产出；`mir-gameplay` 的 `GameplayError` 到 ABI 错误码的映射只在
   `mir-script` 侧维护，避免 `mir-gameplay` 依赖 `mir-script`。
5. **字符串/缓冲区所有权**：UTF-8 数据以“长度约束视图（`ptr,len`）”跨边界，仅在本次同步调用期间
   有效：Rust→C# 由 `mir-script` 拥有并在调用返回后释放，C# 必须当次拷贝/消费，禁止存字段；
   C#→Rust 由 C# 固定托管内存（`GCHandle`/`fixed`）在调用内提供，Rust 在调用内消费后立即复制。
   错误消息与 C# 调用栈遵守同一规则。长期状态一律经句柄或复制 API 持有。
6. **函数表演进与弃用**：函数表按槽位编号，新增能力只能追加槽位到表尾并使 `size` 增长；现有槽位的
   参数/返回签名不可变更。不得复用已发布槽位表示不同语义；废弃槽位保留占位并在 `abi.toml` 标记
   `deprecated`（生成物保留向后兼容声明），下一主版本才可移除。
7. **托管调用与异常边界**：C# 入口用 `try/catch` 捕获异常，把错误码 + UTF-8 消息 + C# 栈写入线程本地
   错误缓冲区，Rust 在每次调用后读取并转成 `ScriptError::ManagedException`（含错误码与栈）；禁止受管
   异常跨越 `extern "C"` 展开。`OnStart/OnUpdate/OnStop` 等入口只允许在引擎主线程的 `update` 阶段
   调用；`ScriptHost` 强制 `!Send + !Sync`，渲染/音频线程禁止调用托管代码。
8. **FFI 加载与平台边界**：`nethost.dll` 的 `get_hostfxr_path` 为 `__stdcall`，`hostfxr.dll` 函数为
   `__cdecl`；`hostfxr.dll` 位于 `dotnet\host\fxr\<版本>\`，host pack 只提供 `nethost.dll`、头文件与
   `libnethost.lib`。首选 `netcorehost`（其 `latest` 特性覆盖 `net11_0`）；若不可用则回退为
   `libloading` + `nethost.dll` 或直接搜索 `dotnet\host\fxr\*\hostfxr.dll` + 最小手写 `hostfxr` 声明，
   来源以本机 SDK host pack 的 `hostfxr.h`/`nethost.h` 为准并记录于本节。`hostfxr_initialize_for_runtime_config`
   可能返回 `Success`、`Success_HostAlreadyInitialized`、`Success_DifferentRuntimeProperties`；同进程按
   “单 runtime、一次初始化、复用一个 primary context”设计，退出只关 context 不卸载 runtime。所有
   `unsafe` 集中于 `mir-script/src/ffi/` 并逐处写 `// SAFETY:`；`ScriptApi` 函数表本身不是 OS handle，
   C# 侧通过 `GCHandle` 固定回调委托并在结束时显式释放。
9. **ALC 与卸载顺序**：全部用户程序集放入 collectible `AssemblyLoadContext`；热重载顺序固定为
   `OnStop` → 停止帧内/定时调用 → 撤销旧绑定并释放委托/`GCHandle` → `Unload` → GC → 新建 ALC 与
   重新加载 → 按稳定对象 ID 重绑 → `OnStart`。构建或加载失败时保留旧 ALC 与旧绑定继续运行，
   错误（含 C# 编译器诊断）以日志形式报告；M8 不实现编辑器 PIE 重启 UI。
10. **依赖方向与场景边界**：`mir-core` 不依赖 `mir-script`，`ScriptHost` 由 `miriya-app` 持有并驱动，
    `miriya-engine` 只做 `pub use mir_script as script` 的导出；`mir-script` 不依赖渲染/窗口/资产/编辑器，
    `mir-gameplay`/`mir-scene`/`mir-input` 不依赖 `mir-script`。M8 的“生成/销毁 Actor”在
    `GameplayWorld` 的 Pawn 语义上验收（`spawn_pawn`/`despawn_pawn` + 位移/事件），不合并三个 ECS World。

## 替代方案

- **不使用 C ABI，直接使用 .NET 托管互操作（`DllImport`/`UnmanagedCallersOnly` 双向导出）**：每个入口
  都要稳定符号名与平台修饰，版本/布局校验难以集中；与 ADR-0006 的“边界只有版本化 C ABI”冲突。
- **使用 C++/COM 风格虚表或 `UnmanagedCallersOnly` 函数指针表**：函数表本质仍是表驱动指针，但语言级
  对象模型与异常传播会泄漏 .NET 运行时语义；保持显式表 + 错误码更易做版本握手与跨语言生成。
- **直接静态链接 `hostfxr` 或依赖 `netcorehost` 默认的下载特性**：会在构建期触发 NuGet 下载或把
  hostfxr 版本钉死；本仓库保持运行时定位 + 版本可报告，不污染离线/发布构建。
- **错误码按函数内联编码、无分段**：无法快速区分参数/状态/托管异常/加载问题，也使生成器难以验证唯一性。
- **句柄直接传 Rust 指针或使用 `IntPtr`**：违反 ADR-0006，且在可卸载 ALC/重绑场景会形成悬垂指针。

## 后续影响

- 正面：ABI 契约、C# 绑定与 Rust 表由同一份 `abi.toml` 生成，版本握手与句柄世代校验可测试、可审查；
  `hostfxr` 加载策略与多上下文返回码有明确落点，后续批次可直接实现 `ScriptHost`。
- 负面：需要维护 `abi.toml` 与生成器本身；表驱动设计下新增能力要同步 `abi.toml`、生成物与两侧校验。
- 约束：任何改变函数表布局、错误码分段、句柄编码或字符串所有权规则的变更都必须先更新本 ADR 与
  `abi.toml`，并经 `mir-bindgen --check` 与 `cargo test -p mir-script` 验证。
- 落地记录（2026-12-28，批次 0）：`netcorehost 0.23.0`（`latest` 特性覆盖 `net11_0`）可拉取并编译，
  构建不触发网络下载；首选路径使用 `libloading` 动态加载本机 SDK host pack 的 `nethost.dll` 并调用
  `__stdcall` 的 `get_hostfxr_path`，失败时扫描 `DOTNET_ROOT`/`PATH`/默认安装目录的
  `host/fxr/<version>/hostfxr.dll`。本机实测（.NET SDK 11.0.100、runtime 11.0.0、Windows x64）：
  定位结果 `C:\Program Files\dotnet\host\fxr\11.0.0\hostfxr.dll`（`via_nethost=true`）；首次
  `hostfxr_initialize_for_runtime_config` 返回 `Success (0)`（primary）；托管默认签名入口
  `int Entry(IntPtr, int32)` 调用返回 42；首个 context 关闭后同配置再次初始化返回
  `Success_HostAlreadyInitialized (1)`；修改 `configProperties` 的配置返回
  `Success_DifferentRuntimeProperties (2)`；无效路径返回 `InvalidConfigFile (0x80008093)`。
  **重要实测发现**：首个 primary context 仍存活时，在同一线程再次调用
  `hostfxr_initialize_for_runtime_config` 会阻塞（hostfxr 内部等待运行时状态流转），因此进程内必须
  保持“单 runtime、单长期 context”，二次初始化仅在 context 关闭后用于探测/兼容校验，不得并发持有。
  详细记录见 `docs/plans/m8-csharp-runtime.md` §7 / §8.1。

