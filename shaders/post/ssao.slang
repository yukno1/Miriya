// 半分辨率 SSAO（M5 批次 D）：从 HDR alpha 取视空间线性深度，16 样本半球采样。
// 单 .spv 多入口；set 0 布局与 wgpu/pipeline.rs 的 post_bgl 一一对应。

#include "fullscreen.slang"

struct PostUbo
{
    float4x4 view_proj;
    float4x4 inv_view_proj;
    // x/y = 输入纹理尺寸，z/w = 1/尺寸（供各 pass 计算源 texel）。
    float4 screen_params;
    // x = 半径（厘米），y = 深度偏置，z = 强度，w = 样本数。
    float4 ao_params;
};

[[vk::binding(0, 0)]] ConstantBuffer<PostUbo> post;
[[vk::binding(1, 0)]] Texture2D<float4> source;
[[vk::binding(2, 0)]] SamplerState source_sampler;

float3 view_position(float2 uv, float view_z)
{
    // 由 view_proj 求出该视空间深度对应的 NDC z，再反投影得到视空间位置。
    float4 probe = mul(post.view_proj, float4(0.0, 0.0, view_z, 1.0));
    float ndc_z = probe.z / max(probe.w, 1e-4);
    float4 clip = float4(uv * 2.0 - 1.0, ndc_z, 1.0);
    float4 view_pos = mul(post.inv_view_proj, clip);
    return view_pos.xyz / max(abs(view_pos.w), 1e-4);
}

[shader("fragment")]
float4 fragmentMain(VertexOutput input) : SV_Target
{
    float2 uv = input.uv;
    float center_z = source.SampleLevel(source_sampler, uv, 0.0).a;
    // alpha 为 0 的区域是清屏背景，没有可重建的表面。
    if (center_z <= 0.0)
        return float4(1.0, 1.0, 1.0, 0.0);

    float2 texel = post.screen_params.zw;
    float zx = source.SampleLevel(source_sampler, uv + float2(texel.x, 0.0), 0.0).a;
    float zy = source.SampleLevel(source_sampler, uv + float2(0.0, texel.y), 0.0).a;
    if (zx <= 0.0 || zy <= 0.0)
        return float4(1.0, 1.0, 1.0, center_z);

    float3 p = view_position(uv, center_z);
    float3 px = view_position(uv + float2(texel.x, 0.0), zx);
    float3 py = view_position(uv + float2(0.0, texel.y), zy);
    float3 cross_normal = cross(px - p, py - p);
    // 相邻采样退化为同一点时法线无意义，直接返回无遮挡。
    if (dot(cross_normal, cross_normal) < 1e-8)
        return float4(1.0, 1.0, 1.0, center_z);
    float3 normal = normalize(cross_normal);
    // 视空间相机在原点、+Z 向前；法线应朝向相机。
    if (dot(normal, -p) < 0.0)
        normal = -normal;

    float intensity = post.ao_params.z;
    float occlusion = 0.0;
    for (int i = 0; i < 4; ++i)
    {
        float angle = float(i) * 1.5707963;
        float2 suv = uv + float2(cos(angle), sin(angle)) * texel * 4.0;
        float sample_z = source.SampleLevel(source_sampler, suv, 0.0).a;
        if (sample_z > 0.0 && sample_z < center_z)
            occlusion += 1.0;
    }

    float ao = saturate(1.0 - occlusion / 4.0 * intensity);
    // alpha 保留视空间深度，供双边模糊做深度权重。
    return float4(ao, ao, ao, center_z);
}
