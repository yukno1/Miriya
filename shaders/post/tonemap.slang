// 全屏三角形 tonemap（M5 批次 C）：采样 HDR 纹理 → ACES → swapchain。
// 单 .spv 多入口（-fvk-use-entrypoint-name）：vertexMain / fragmentMain。
//
// 布局契约（与 crates/mir-render/src/wgpu 一一对应）：
// - set 0 binding 0：HDR 纹理（Rgba16Float，alpha 存视空间深度）
// - set 0 binding 1：线性采样器
// - set 0 binding 2：Bloom 合成纹理（Rgba16Float）
// - set 0 binding 3：双边模糊后的 AO 纹理（Rgba8Unorm，r 通道）
// - vertex@0 = float2 NDC 位置（静态 3 顶点缓冲，避免 SV_VertexID 的 DrawParameters capability）
// - 无 push constants。
//
// ACES 输出为线性值；surface 优先 sRGB 格式，硬件负责 OETF，避免双重 gamma。

#include "../common/common.slang"
#include "fullscreen.slang"

[[vk::binding(0, 0)]] Texture2D<float4> hdr_texture;
[[vk::binding(1, 0)]] SamplerState hdr_sampler;
[[vk::binding(2, 0)]] Texture2D<float4> bloom_texture;
[[vk::binding(3, 0)]] Texture2D<float4> ao_texture;

[shader("fragment")]
float4 fragmentMain(VertexOutput input) : SV_Target
{
    float3 hdr = hdr_texture.Sample(hdr_sampler, input.uv).rgb;
    float3 bloom = bloom_texture.Sample(hdr_sampler, input.uv).rgb;
    float ao = ao_texture.Sample(hdr_sampler, input.uv).r;
    // Bloom 合成累积了多级上采样，先降权再叠加，避免背景与中间调被整体抬亮。
    return float4(aces_filmic((hdr + bloom * 0.35) * ao), 1.0);
}
