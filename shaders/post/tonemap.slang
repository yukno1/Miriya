// 全屏三角形 tonemap（M5 批次 C）：采样 HDR 纹理 → ACES → swapchain。
// 单 .spv 多入口（-fvk-use-entrypoint-name）：vertexMain / fragmentMain。
//
// 布局契约（与 crates/mir-render/src/wgpu 一一对应）：
// - set 0 binding 0：HDR 纹理（R16G16B16A16Sfloat）
// - set 0 binding 1：线性采样器
// - vertex@0 = float2 NDC 位置（静态 3 顶点缓冲，避免 SV_VertexID 的 DrawParameters capability）
// - 无 push constants。
//
// ACES 输出为线性值；surface 优先 sRGB 格式，硬件负责 OETF，避免双重 gamma。

#include "../common/common.slang"

[[vk::binding(0, 0)]] Texture2D<float4> hdr_texture;
[[vk::binding(1, 0)]] SamplerState hdr_sampler;

struct VertexInput
{
    [[vk::location(0)]] float2 position : POSITION;
};

struct VertexOutput
{
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

[shader("vertex")]
VertexOutput vertexMain(VertexInput input)
{
    VertexOutput output;
    // 静态大三角形：NDC (-1,-1) / (3,-1) / (-1,3)，UV 由 NDC 线性映射。
    output.position = float4(input.position, 0.0, 1.0);
    output.uv = input.position * 0.5 + 0.5;
    return output;
}

[shader("fragment")]
float4 fragmentMain(VertexOutput input) : SV_Target
{
    float3 hdr = hdr_texture.Sample(hdr_sampler, input.uv).rgb;
    return float4(aces_filmic(hdr), 1.0);
}
