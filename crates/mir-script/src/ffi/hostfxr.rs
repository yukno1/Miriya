//! `hostfxr.dll` 加载、runtime 初始化与托管入口调用（批次 0 PoC）。
//!
//! 多上下文语义（`hostfxr.h` / `host_error_codes.h`）：
//! - `Success` (0)：本次为 primary 上下文；
//! - `Success_HostAlreadyInitialized` (1)：已有上下文，返回兼容的 secondary；
//! - `Success_DifferentRuntimeProperties` (2)：runtime 属性不同但仍可继续；
//! - `< 0`：失败（如 `CoreHostIncompatibleConfig`）。
//!
//! 同进程设计为“单 runtime、一次初始化、复用 primary context”；退出只关闭 context，
//! 不粗暴卸载 runtime。

use std::fmt;
use std::path::{Path, PathBuf};

use netcorehost::error::{HostingError, HostingResult, HostingSuccess};
use netcorehost::hostfxr::{Hostfxr, HostfxrContext as RawContext, InitializedForRuntimeConfig};
use netcorehost::pdcstring::{PdCString, PdChar};
use thiserror::Error;

use super::nethost::{HostfxrLocation, NethostError, locate_hostfxr_path};

/// `hostfxr_initialize_for_runtime_config` 的三种成功返回码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitStatus {
    /// 首次初始化，当前上下文为 primary。
    Primary,
    /// 已有 runtime，本次获得兼容的 secondary 上下文。
    AlreadyInitialized,
    /// 已有 runtime，且 runtime 属性存在差异；由调用方判断是否可接受。
    DifferentRuntimeProperties,
}

impl InitStatus {
    /// 对应 `hostfxr.h` / `host_error_codes.h` 的原始状态码。
    pub const fn raw_code(self) -> i32 {
        match self {
            Self::Primary => 0,
            Self::AlreadyInitialized => 1,
            Self::DifferentRuntimeProperties => 2,
        }
    }
}

/// hostfxr 初始化 / 托管调用错误。
#[derive(Debug, Error)]
pub enum HostfxrError {
    /// 未能定位 `hostfxr.dll`。
    #[error(transparent)]
    HostfxrNotFound(#[from] NethostError),
    /// `hostfxr.dll` 加载失败。
    #[error("加载 hostfxr 失败: {0}")]
    LoadFailed(String),
    /// `hostfxr_initialize_for_runtime_config` 失败（附原始返回码）。
    #[error("hostfxr_initialize_for_runtime_config 失败: {} ({code:#010X})", describe_status(*code))]
    InitializeFailed {
        /// hostfxr 返回的原始状态码。
        code: i32,
        /// 人类可读补充信息（如配置路径）。
        detail: String,
    },
    /// 获取 `load_assembly_and_get_function_pointer` 委托失败。
    #[error("hostfxr_get_runtime_delegate 失败: {0}")]
    DelegateFailed(HostingError),
    /// 托管程序集或入口缺失/签名不匹配。
    #[error("加载托管入口失败: {0}")]
    EntryPointFailed(String),
}

/// 已加载的 `hostfxr.dll`。
pub struct RuntimeHost {
    hostfxr: Hostfxr,
    location: HostfxrLocation,
}

/// 已初始化的 runtime 上下文；`Drop` 时调用 `hostfxr_close`。
pub struct HostfxrContext {
    inner: RawContext<InitializedForRuntimeConfig>,
    primary: bool,
    status: InitStatus,
}

impl fmt::Debug for RuntimeHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeHost")
            .field("dotnet_root", &self.hostfxr.get_dotnet_root())
            .field("hostfxr", &self.location.path)
            .field("via_nethost", &self.location.via_nethost)
            .finish()
    }
}

impl fmt::Debug for HostfxrContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostfxrContext")
            .field("primary", &self.primary)
            .field("status", &self.status)
            .finish()
    }
}

/// 定位并加载 `hostfxr.dll`。
pub fn load_hostfxr() -> Result<RuntimeHost, HostfxrError> {
    let location = locate_hostfxr_path()?;
    let hostfxr = Hostfxr::load_from_path(&location.path)
        .map_err(|error| HostfxrError::LoadFailed(error.to_string()))?;
    Ok(RuntimeHost { hostfxr, location })
}

impl RuntimeHost {
    /// 已加载的 `hostfxr.dll` 对应的 `.NET` 根目录。
    pub fn dotnet_root(&self) -> PathBuf {
        self.hostfxr.get_dotnet_root()
    }

    /// `hostfxr.dll` 的加载路径。
    pub fn hostfxr_path(&self) -> &Path {
        &self.location.path
    }

    /// 是否经由 `nethost.dll` 的 `get_hostfxr_path` 定位。
    pub fn via_nethost(&self) -> bool {
        self.location.via_nethost
    }

    /// 用 `runtimeconfig.json` 初始化 runtime 上下文。
    ///
    /// 返回 `(上下文, 初始化状态)`；secondaries 允许复用已加载的 runtime。
    pub fn initialize_runtime_config(
        &self,
        runtime_config: &Path,
    ) -> Result<(HostfxrContext, InitStatus), HostfxrError> {
        let config = PdCString::from_os_str(runtime_config.as_os_str()).map_err(|error| {
            HostfxrError::InitializeFailed {
                code: -1,
                detail: error.to_string(),
            }
        })?;

        // SAFETY: `config` 是由 `PdCString` 持有的 NUL 终止平台字符串；hostfxr 返回的 context
        // 句柄由 `HostfxrContext` 的 Drop 通过 `hostfxr_close` 释放。
        let context = self
            .hostfxr
            .initialize_for_runtime_config(&config)
            .map_err(|error| HostfxrError::InitializeFailed {
                code: error.value() as i32,
                detail: error.to_string(),
            })?;

        let primary = context.is_primary();
        let status = if primary {
            InitStatus::Primary
        } else {
            // `netcorehost` 只暴露 primary/secondary 布尔；secondary 可能是 1 或 2。
            InitStatus::AlreadyInitialized
        };
        Ok((
            HostfxrContext {
                inner: context,
                primary,
                status,
            },
            status,
        ))
    }

    /// 仅探测 `hostfxr_initialize_for_runtime_config` 的原始返回码，并立即关闭上下文。
    ///
    /// 用于 PoC 记录 `Success` / `Success_HostAlreadyInitialized` /
    /// `Success_DifferentRuntimeProperties` 的语义。直接加载同一 `hostfxr.dll` 的
    /// 符号调用，确保拿到未经高层封装裁剪的原始状态码。
    pub fn probe_runtime_config_status(&self, runtime_config: &Path) -> Result<i32, HostfxrError> {
        let config = PdCString::from_os_str(runtime_config.as_os_str()).map_err(|error| {
            HostfxrError::InitializeFailed {
                code: -1,
                detail: error.to_string(),
            }
        })?;

        // SAFETY: `location.path` 是已确认存在且刚被 netcorehost 加载的 hostfxr.dll；
        // `Library` 在本函数返回前保持存活，函数指针只在当前作用域内调用。
        let library = unsafe { libloading::Library::new(&self.location.path) }
            .map_err(|error| HostfxrError::LoadFailed(error.to_string()))?;
        // SAFETY: 符号名与签名来自 SDK host pack `hostfxr.h`（`HOSTFXR_CALLTYPE` 在
        // Windows 为 `__cdecl`，对应 `extern "C"`）。`hostfxr_initialize_parameters`
        // 传空指针表示默认参数。
        let initialize: unsafe extern "C" fn(
            *const PdChar,
            *const std::ffi::c_void,
            *mut *const std::ffi::c_void,
        ) -> i32 = unsafe {
            *library
                .get(b"hostfxr_initialize_for_runtime_config\0")
                .map_err(|error| HostfxrError::LoadFailed(error.to_string()))?
        };
        // SAFETY: 同上。
        let close: unsafe extern "C" fn(*const std::ffi::c_void) -> i32 = unsafe {
            *library
                .get(b"hostfxr_close\0")
                .map_err(|error| HostfxrError::LoadFailed(error.to_string()))?
        };

        let mut handle: *const std::ffi::c_void = std::ptr::null();
        // SAFETY: `config` 为有效 NUL 终止 UTF-16 字符串；`parameters` 为空；`handle`
        // 为有效输出指针。返回 0/1/2 时上下文有效，立即用同一个库的 `hostfxr_close` 关闭。
        let code = unsafe { initialize(config.as_ptr(), std::ptr::null(), &mut handle) };
        if (0..=2).contains(&code) && !handle.is_null() {
            // SAFETY: `handle` 由紧邻的初始化调用产生且尚未关闭。
            unsafe {
                let _ = close(handle);
            }
        }
        Ok(code)
    }
}

impl HostfxrContext {
    /// 是否为本进程内创建的第一个上下文。
    pub fn is_primary(&self) -> bool {
        self.primary
    }

    /// 初始化阶段的状态码语义。
    pub fn status(&self) -> InitStatus {
        self.status
    }

    /// 调用托管程序集中的静态入口（默认签名 `int Entry(IntPtr args, int32 sizeBytes)`）。
    pub fn call_entry(
        &self,
        assembly_path: &Path,
        type_name: &str,
        method_name: &str,
    ) -> Result<i32, HostfxrError> {
        let assembly = PdCString::from_os_str(assembly_path.as_os_str())
            .map_err(|error| HostfxrError::EntryPointFailed(error.to_string()))?;
        let type_name = PdCString::try_from(type_name)
            .map_err(|error| HostfxrError::EntryPointFailed(error.to_string()))?;
        let method_name = PdCString::try_from(method_name)
            .map_err(|error| HostfxrError::EntryPointFailed(error.to_string()))?;
        let loader = self
            .inner
            .get_delegate_loader_for_assembly(assembly)
            .map_err(HostfxrError::DelegateFailed)?;
        let entry = loader
            .get_function_with_default_signature(type_name.as_ref(), method_name.as_ref())
            .map_err(|error| HostfxrError::EntryPointFailed(error.to_string()))?;
        // SAFETY: 托管入口按默认签名 `int(IntPtr, int32)` 声明；空参数块长度 0 合法。
        let result = unsafe { entry(std::ptr::null_mut(), 0) };
        Ok(result)
    }
}

/// 把 hostfxr 返回码转成人类可读文本，保留原始码值。
pub fn describe_status(code: i32) -> String {
    match HostingResult::from(code).into_result() {
        Ok(HostingSuccess::Success) => "Success".to_owned(),
        Ok(HostingSuccess::HostAlreadyInitialized) => "Success_HostAlreadyInitialized".to_owned(),
        Ok(HostingSuccess::DifferentRuntimeProperties) => {
            "Success_DifferentRuntimeProperties".to_owned()
        }
        Ok(HostingSuccess::Unknown(raw)) => format!("Unknown({raw:#010X})"),
        Err(error) => format!("{error:?}"),
    }
}
