//! 批次 0 hostfxr PoC 的集成测试：定位、加载与无 .NET 环境时的显式诊断。

use mir_script::ffi::{describe_status, load_hostfxr, locate_hostfxr_path};

#[test]
fn locate_hostfxr_or_report_missing_environment() {
    match locate_hostfxr_path() {
        Ok(location) => {
            assert!(
                location.path.is_file(),
                "定位到的 hostfxr 必须存在: {}",
                location.path.display()
            );
        }
        Err(error) => {
            // 未安装 .NET SDK/运行时：显式 skip 并说明，不把环境缺失当作崩溃。
            eprintln!("skip: 未找到 hostfxr 环境: {error}");
        }
    }
}

#[test]
fn hostfxr_load_is_error_not_panic_without_environment() {
    match load_hostfxr() {
        Ok(host) => {
            assert!(host.dotnet_root().is_dir());
            assert!(host.hostfxr_path().is_file());
        }
        Err(error) => {
            eprintln!("skip: 无法加载 hostfxr: {error}");
        }
    }
}

#[test]
fn status_descriptions_match_host_error_codes() {
    assert_eq!(describe_status(0), "Success");
    assert_eq!(describe_status(1), "Success_HostAlreadyInitialized");
    assert_eq!(describe_status(2), "Success_DifferentRuntimeProperties");
    assert!(describe_status(0x80008093u32 as i32).contains("InvalidConfigFile"));
}
