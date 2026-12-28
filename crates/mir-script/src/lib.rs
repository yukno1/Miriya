//! Miriya C# 脚本宿主。
//!
//! 结构：`ffi/` 集中承载 `hostfxr`/`nethost` 的 FFI 加载与最小 PoC；
//! 其余模块保持 `#![forbid(unsafe_code)]`。具体设计见 `docs/adr/0016-script-abi与版本策略.md`。

#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

/// FFI 层：`hostfxr`/`nethost` 加载与调用（unsafe 仅限本模块，见 ADR-0016）。
#[allow(unsafe_code)]
pub mod ffi;
