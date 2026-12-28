//! `nethost.dll`/`hostfxr.dll` 定位（批次 0 PoC）。
//!
//! 先尝试动态加载本机 SDK host pack 的 `nethost.dll` 并调用 `get_hostfxr_path`
//! （`NETHOST_CALLTYPE` 为 `__stdcall`，Rust 侧即 `extern "system"`），失败时回退扫描
//! `DOTNET_ROOT`、`PATH` 中 `dotnet.exe` 所在目录与默认安装目录下的
//! `host/fxr/<version>/hostfxr.dll`。

use std::path::{Path, PathBuf};

use netcorehost::pdcstring::PdChar;

use thiserror::Error;

/// 定位结果及所用方式。
#[derive(Debug, Clone)]
pub struct HostfxrLocation {
    /// `hostfxr.dll` 完整路径。
    pub path: PathBuf,
    /// 是否经 `nethost.dll` 的 `get_hostfxr_path` 定位。
    pub via_nethost: bool,
}

/// `hostfxr` 定位失败原因。
#[derive(Debug, Error)]
pub enum NethostError {
    /// `nethost` 与手动扫描都未能找到 `hostfxr.dll`。
    #[error("无法定位 hostfxr.dll（{detail}）")]
    NotFound {
        /// 诊断细节（各处搜索失败原因）。
        detail: String,
    },
}

/// 定位 `hostfxr.dll`：优先 `nethost.dll` 的 `get_hostfxr_path`，否则扫描 `.NET` 安装目录。
pub fn locate_hostfxr_path() -> Result<HostfxrLocation, NethostError> {
    let mut failures: Vec<String> = Vec::new();

    match locate_via_nethost() {
        Ok(path) => {
            return Ok(HostfxrLocation {
                path,
                via_nethost: true,
            });
        }
        Err(error) => failures.push(format!("nethost: {error}")),
    }

    match scan_host_fxr() {
        Some(path) => Ok(HostfxrLocation {
            path,
            via_nethost: false,
        }),
        None => {
            failures.push("扫描 DOTNET_ROOT/PATH/默认安装目录未找到 host/fxr".to_owned());
            Err(NethostError::NotFound {
                detail: failures.join("; "),
            })
        }
    }
}

/// 扫描 `host/fxr/<version>/hostfxr.dll`，按版本号取最高。
pub fn scan_host_fxr() -> Option<PathBuf> {
    scan_host_fxr_in(&candidate_dotnet_roots())
}

fn scan_host_fxr_in(roots: &[PathBuf]) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for root in roots {
        let fxr_dir = root.join("host").join("fxr");
        let Ok(entries) = std::fs::read_dir(&fxr_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path().join(hostfxr_file_name());
            if path.is_file() {
                candidates.push(path);
            }
        }
    }

    candidates.sort_by_key(|path| version_key(path));
    candidates.pop()
}

/// 在 SDK host pack 中查找 `nethost.dll` 并调用 `get_hostfxr_path`。
fn locate_via_nethost() -> Result<PathBuf, String> {
    let nethost_path = find_nethost_dll().ok_or_else(|| "未找到 nethost.dll".to_owned())?;

    // SAFETY: `nethost_path` 是已确认存在的动态库；加载后的符号仅在本函数内使用，
    // `Library` 在返回前保持存活。`get_hostfxr_path` 的调用约定为 `__stdcall`
    // （Windows 对应 `extern "system"`），签名来自 SDK host pack `nethost.h`。
    let library = unsafe { libloading::Library::new(&nethost_path) }
        .map_err(|error| format!("加载 {} 失败: {error}", nethost_path.display()))?;
    // SAFETY: 符号名与签名来自 `nethost.h`；第三个参数传空指针表示默认查找。
    let get_hostfxr_path: unsafe extern "system" fn(
        *mut PdChar,
        *mut usize,
        *const std::ffi::c_void,
    ) -> i32 = unsafe {
        *library
            .get(b"get_hostfxr_path\0")
            .map_err(|error| format!("解析 get_hostfxr_path 失败: {error}"))?
    };

    let mut buffer = vec![PdChar::default(); 1024];
    let mut size = buffer.len();
    // SAFETY: `buffer` 与 `size` 有效，`parameters` 为空指针；返回非 0 时改写大小为
    // 所需字符数，第二次调用用该大小重新分配后重试。
    let code = unsafe { get_hostfxr_path(buffer.as_mut_ptr(), &mut size, std::ptr::null()) };
    let code = if code == 0x80008098u32 as i32 && size > buffer.len() {
        buffer.resize(size, 0);
        // SAFETY: 同上，缓冲区已按 `get_hostfxr_path` 要求的字符数扩容。
        unsafe { get_hostfxr_path(buffer.as_mut_ptr(), &mut size, std::ptr::null()) }
    } else {
        code
    };
    if code != 0 {
        return Err(format!("get_hostfxr_path 返回 {code:#010X}"));
    }

    let len = size.saturating_sub(1).min(buffer.len());
    #[cfg(windows)]
    let path = {
        use std::os::windows::ffi::OsStringExt as _;
        PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]))
    };
    #[cfg(not(windows))]
    let path = {
        let bytes = buffer[..len]
            .iter()
            .map(|unit| *unit as u8)
            .collect::<Vec<u8>>();
        PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
    };
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!(
            "get_hostfxr_path 返回不存在的路径: {}",
            path.display()
        ))
    }
}

fn find_nethost_dll() -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let prefer_x64 = cfg!(target_pointer_width = "64");
    if let Some(dir) = std::env::var_os("NETHOST_LIB_DIR") {
        roots.push(PathBuf::from(dir));
    }
    if let Some(root) = std::env::var_os("DOTNET_ROOT") {
        roots.push(PathBuf::from(root));
    }
    #[cfg(windows)]
    roots.push(PathBuf::from(r"C:\Program Files\dotnet"));
    #[cfg(windows)]
    if !prefer_x64 {
        roots.push(PathBuf::from(r"C:\Program Files (x86)\dotnet"));
    }
    if prefer_x64 {
        roots.retain(|root| !is_x86_root(root));
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    for root in roots {
        let direct = root.join(nethost_file_name());
        if direct.is_file() {
            candidates.push(direct);
        }
        let packs = root.join("packs");
        let Ok(pack_entries) = std::fs::read_dir(&packs) else {
            continue;
        };
        for pack in pack_entries.flatten() {
            let name = pack.file_name().to_string_lossy().into_owned();
            if !name.starts_with(&host_pack_prefix()) {
                continue;
            }
            let Ok(version_entries) = std::fs::read_dir(pack.path()) else {
                continue;
            };
            for version_entry in version_entries.flatten() {
                let native = version_entry
                    .path()
                    .join("runtimes")
                    .join(host_pack_arch())
                    .join("native")
                    .join(nethost_file_name());
                if native.is_file() {
                    candidates.push(native);
                }
            }
        }
    }

    candidates.sort_by_key(|path| version_key(path));
    candidates.pop()
}

fn candidate_dotnet_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let prefer_x64 = cfg!(target_pointer_width = "64");
    if let Some(root) = std::env::var_os("DOTNET_ROOT") {
        roots.push(PathBuf::from(root));
    }
    if !prefer_x64 && let Some(root) = std::env::var_os("DOTNET_ROOT(x86)") {
        roots.push(PathBuf::from(root));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for entry in std::env::split_paths(&path) {
            if entry.join("dotnet.exe").is_file() || entry.join("dotnet").is_file() {
                roots.push(entry);
            }
        }
    }
    #[cfg(windows)]
    {
        roots.push(PathBuf::from(r"C:\Program Files\dotnet"));
        if !prefer_x64 {
            roots.push(PathBuf::from(r"C:\Program Files (x86)\dotnet"));
        }
    }
    if prefer_x64 {
        // 64 位进程无法加载 x86 hostfxr，同版本时避免回退扫描误选。
        roots.retain(|root| !is_x86_root(root));
    }
    roots
}

fn is_x86_root(path: &Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .to_ascii_lowercase()
            .contains("(x86)")
    })
}

fn host_pack_arch() -> &'static str {
    if cfg!(target_pointer_width = "64") {
        "win-x64"
    } else {
        "win-x86"
    }
}

fn host_pack_prefix() -> String {
    format!("Microsoft.NETCore.App.Host.{}", host_pack_arch())
}

fn hostfxr_file_name() -> &'static str {
    if cfg!(windows) {
        "hostfxr.dll"
    } else {
        "libhostfxr.so"
    }
}

fn nethost_file_name() -> &'static str {
    if cfg!(windows) {
        "nethost.dll"
    } else {
        "libnethost.so"
    }
}

fn version_key(path: &Path) -> Vec<u64> {
    // 取路径中最近一个类似版本号的目录名（fxr 版本或 host pack 版本）。
    let mut best: Vec<u64> = Vec::new();
    for component in path.ancestors().filter_map(|p| p.file_name()) {
        let text = component.to_string_lossy();
        if !text.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let numbers: Vec<u64> = text
            .split('.')
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect();
        if numbers > best {
            best = numbers;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x86_roots_are_detected() {
        assert!(is_x86_root(Path::new(r"C:\Program Files (x86)\dotnet")));
        assert!(!is_x86_root(Path::new(r"C:\Program Files\dotnet")));
    }

    #[test]
    fn candidate_roots_match_process_architecture() {
        if cfg!(target_pointer_width = "64") {
            assert!(
                candidate_dotnet_roots()
                    .iter()
                    .all(|root| !is_x86_root(root)),
                "64 位进程不应扫描 x86 安装目录"
            );
        }
    }
}
