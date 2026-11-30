// SSAO 双边模糊（M5 批次 D）：3×3 高斯权重 × 深度差权重，避免跨边缘渗漏。
// set 0：binding0 UBO（源尺寸），binding1 AO 纹理，binding2 线性采样器。

#include "fullscreen.slang"

struct PostUbo
{
    float4x4 view_proj;
    float4x4 inv_view_proj;
    float4 screen_params;
    float4 ao_params;
};

[[vk::binding(0, 0)]] ConstantBuffer<PostUbo> post;
[[vk::binding(1, 0)]] Texture2D<float4> source;
[[vk::binding(2, 0)]] SamplerState source_sampler;

[shader("fragment")]
float4 fragmentMain(VertexOutput input) : SV_Target
{
    float2 uv = input.uv;
    float2 texel = post.screen_params.zw;
    float4 center = source.SampleLevel(source_sampler, uv, 0.0);
    float center_z = center.a;

    float sum = 0.0;
    float weight_sum = 0.0;
    const float weights[3] = { 0.25, 0.5, 0.25 };
    for (int y = -1; y <= 1; ++y)
    {
        for (int x = -1; x <= 1; ++x)
        {
            float2 offset = float2(float(x), float(y)) * texel;
            float4 tap = source.SampleLevel(source_sampler, uv + offset, 0.0);
            float spatial = weights[x + 1] * weights[y + 1];
            float depth_delta = abs(tap.a - center_z);
            float bilateral = exp(-depth_delta * 0.02);
            float weight = spatial * bilateral;
            sum += tap.r * weight;
            weight_sum += weight;
        }
    }

    float ao = sum / max(weight_sum, 1e-4);
    return float4(ao, ao, ao, center_z);
}
