//! `hostfxr`/`nethost` FFI 边界（批次 0 PoC）。
//!
//! 所有 `unsafe` 调用集中在本模块，逐处标注 `// SAFETY:`。

mod hostfxr;
mod nethost;

pub use hostfxr::{
    HostfxrContext, HostfxrError, InitStatus, RuntimeHost, describe_status, load_hostfxr,
};
pub use nethost::{NethostError, locate_hostfxr_path};
