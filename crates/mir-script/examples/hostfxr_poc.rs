//! 批次 0 hostfxr PoC：定位/加载 .NET 11 runtime，调用托管默认签名入口并记录多上下文返回码。
//!
//! 运行：`cargo run -p mir-script --example hostfxr_poc`。
//!
//! 实测结论（2026-12-28，.NET SDK 11.0.100 / runtime 11.0.0，Windows x64）：
//! - `nethost.dll`（host pack 的 `get_hostfxr_path`，`__stdcall`）可定位到
//!   `C:\Program Files\dotnet\host\fxr\11.0.0\hostfxr.dll`；
//! - 首次 `hostfxr_initialize_for_runtime_config` 返回 `Success (0)`（primary）；
//! - 同一配置在首个 context 关闭后再次初始化返回 `Success_HostAlreadyInitialized (1)`；
//! - 属性不同的配置返回 `Success_DifferentRuntimeProperties (2)`；
//! - 首个 primary context 仍存活时再次初始化会阻塞（hostfxr 内部锁依赖运行时状态流转），
//!   因此同进程只保留一个长期 context，退出时只关闭 context、不卸载 runtime。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use mir_script::ffi::{describe_status, load_hostfxr};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("== hostfxr PoC ==");
    let host = load_hostfxr()?;
    println!("hostfxr: {}", host.hostfxr_path().display());
    println!("dotnet_root: {}", host.dotnet_root().display());
    println!("via_nethost: {}", host.via_nethost());

    let fixture = build_fixture()?;
    let runtime_config = fixture.join("Poc.runtimeconfig.json");
    let assembly = fixture.join("Poc.dll");
    println!("runtimeconfig: {}", runtime_config.display());

    // 1. 首次初始化：Success (0, primary)。
    let (ctx, status) = host.initialize_runtime_config(&runtime_config)?;
    println!(
        "init #1: is_primary={} status={status:?} raw={} ({})",
        ctx.is_primary(),
        status.raw_code(),
        describe_status(status.raw_code())
    );

    // 2. 调用托管默认签名入口。
    let result = ctx.call_entry(&assembly, "Miriya.Poc.EntryPoint, Poc", "Hello")?;
    println!("call_entry result: {result}");
    assert_eq!(result, 42, "托管入口返回值应为 42");

    // 3. 缺失入口与无效配置都返回明确错误（不崩溃）。
    println!(
        "missing entry: {:?}",
        ctx.call_entry(&assembly, "Miriya.Poc.EntryPoint, Poc", "Missing")
    );
    drop(ctx);
    println!("context closed（runtime 仍在进程内）");

    // 4. context 关闭后探测原始返回码：
    //    - 同一配置 -> Success_HostAlreadyInitialized (1)
    //    - 属性不同 -> Success_DifferentRuntimeProperties (2)
    //    - 无效路径 -> 负数错误码
    let same = host.probe_runtime_config_status(&runtime_config)?;
    println!("probe same config: {same} ({})", describe_status(same));
    let different = host.probe_runtime_config_status(&write_different_config(&runtime_config)?)?;
    println!(
        "probe different config: {different} ({})",
        describe_status(different)
    );
    let invalid =
        host.probe_runtime_config_status(Path::new("definitely-not-present.runtimeconfig.json"))?;
    println!(
        "probe invalid config: {invalid} ({})",
        describe_status(invalid)
    );

    println!("PoC done");
    Ok(())
}

fn write_different_config(base: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let text = std::fs::read_to_string(base)?;
    let modified = text.replace(
        "\"System.Runtime.Serialization.EnableUnsafeBinaryFormatterSerialization\": false",
        "\"System.Runtime.Serialization.EnableUnsafeBinaryFormatterSerialization\": false,\n      \"System.Globalization.Invariant\": true",
    );
    let path = base.with_file_name("PocDiff.runtimeconfig.json");
    std::fs::write(&path, modified)?;
    Ok(path)
}

fn build_fixture() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let source_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("hostfxr_poc")
        .join("fixture");
    let work_dir = std::env::temp_dir().join(format!("miriya-m8-poc-{}", std::process::id()));
    let out_dir = work_dir.join("out");
    if work_dir.exists() {
        std::fs::remove_dir_all(&work_dir)?;
    }
    std::fs::create_dir_all(&out_dir)?;
    std::fs::copy(source_dir.join("Poc.csproj"), work_dir.join("Poc.csproj"))?;
    std::fs::copy(source_dir.join("Program.cs"), work_dir.join("Program.cs"))?;

    let status = Command::new("dotnet")
        .args(["build", "-c", "Release", "--nologo", "-o"])
        .arg(&out_dir)
        .arg(work_dir.join("Poc.csproj"))
        .status()?;
    if !status.success() {
        return Err(format!("dotnet build 失败: {status}").into());
    }
    std::io::stdout().flush()?;
    Ok(out_dir)
}
