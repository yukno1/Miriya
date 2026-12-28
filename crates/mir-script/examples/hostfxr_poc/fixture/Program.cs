using System;
using System.Runtime.InteropServices;

namespace Miriya.Poc;

/// <summary>批次 0 hostfxr PoC 入口。</summary>
public static class EntryPoint
{
    /// <summary>默认签名入口：返回固定结果用于验证托管调用链路。</summary>
    public static int Hello(IntPtr args, int sizeBytes) => 42;
}
