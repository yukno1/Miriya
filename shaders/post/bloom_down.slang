// Bloom 下采样（M5 批次 D）：5 抽头盒式滤波，输入为上一级 HDR mip。
// 首级（ao_params.w > 0.5）先做软阈值亮度提取，避免背景/低亮区域被整体抬亮。
// set 0：binding0 UBO（源 texel），binding1 源纹理，binding2 线性采样器。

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

float3 bloom_extract(float3 color)
{
    float luminance = dot(color, float3(0.2126, 0.7152, 0.0722));
    const float threshold = 1.0;
    const float knee = 0.25;
    float soft = clamp(luminance - threshold + knee, 0.0, 2.0 * knee);
    soft = soft * soft / (4.0 * knee + 1e-4);
    float contribution = max(soft, luminance - threshold) / max(luminance, 1e-4);
    return color * saturate(contribution);
}

float3 sample_source(float2 sample_uv)
{
    float3 color = source.SampleLevel(source_sampler, sample_uv, 0.0).rgb;
    return post.ao_params.w > 0.5 ? bloom_extract(color) : color;
}

[shader("fragment")]
float4 fragmentMain(VertexOutput input) : SV_Target
{
    float2 uv = input.uv;
    float2 texel = post.screen_params.zw;
    float3 color = sample_source(uv) * 0.5;
    color += sample_source(uv + float2(-1.0, -1.0) * texel) * 0.125;
    color += sample_source(uv + float2( 1.0, -1.0) * texel) * 0.125;
    color += sample_source(uv + float2(-1.0,  1.0) * texel) * 0.125;
    color += sample_source(uv + float2( 1.0,  1.0) * texel) * 0.125;
    return float4(color, 0.0);
}
