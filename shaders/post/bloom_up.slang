// Bloom 上采样（M5 批次 D）：9 抽头 tent 滤波；管线使用加法混合写入 bloom_composite。
// set 0：binding0 UBO（源 texel），binding1 源 mip，binding2 线性采样器。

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
    float3 color = source.SampleLevel(source_sampler, uv, 0.0).rgb * 4.0;
    color += source.SampleLevel(source_sampler, uv + float2(-1.0, 0.0) * texel, 0.0).rgb * 2.0;
    color += source.SampleLevel(source_sampler, uv + float2( 1.0, 0.0) * texel, 0.0).rgb * 2.0;
    color += source.SampleLevel(source_sampler, uv + float2(0.0, -1.0) * texel, 0.0).rgb * 2.0;
    color += source.SampleLevel(source_sampler, uv + float2(0.0,  1.0) * texel, 0.0).rgb * 2.0;
    color += source.SampleLevel(source_sampler, uv + float2(-1.0, -1.0) * texel, 0.0).rgb;
    color += source.SampleLevel(source_sampler, uv + float2( 1.0, -1.0) * texel, 0.0).rgb;
    color += source.SampleLevel(source_sampler, uv + float2(-1.0,  1.0) * texel, 0.0).rgb;
    color += source.SampleLevel(source_sampler, uv + float2( 1.0,  1.0) * texel, 0.0).rgb;
    return float4(color / 16.0, 0.0);
}
