// M5 批次 E：GGX 预过滤高光 cubemap（128²，5 mip，一次性预计算）。
// 源 cubemap 只有 mip0；粗糙度通过采样分布体现，避免新增 cube mip 生成 pass。

#include "../common/common.slang"
#include "../post/fullscreen.slang"

struct IblPassUbo
{
    float4 params; // x = face, y = mip, z = mipCount-1, w = source size
};

[[vk::binding(0, 0)]] ConstantBuffer<IblPassUbo> pass;
[[vk::binding(1, 0)]] TextureCube<float4> source;
[[vk::binding(2, 0)]] SamplerState source_sampler;

static const uint SAMPLE_COUNT = 64u;

[shader("fragment")]
float4 fragmentMain(VertexOutput input) : SV_Target
{
    uint face = uint(pass.params.x + 0.5);
    uint mip = uint(pass.params.y + 0.5);
    float max_mip = max(pass.params.z, 1.0);
    float roughness = clamp(float(mip) / max_mip, 0.0, 1.0);
    float alpha = max(roughness * roughness, 0.02);

    float3 n = cube_direction(face, input.uv);
    float3 v = n;
    float3 sum = float3(0.0, 0.0, 0.0);
    float weight = 0.0;
    for (uint i = 0u; i < SAMPLE_COUNT; ++i)
    {
        float2 xi = float2((float(i) + 0.5) / float(SAMPLE_COUNT),
            frac(float(i) * 0.61803398875 + 0.5));
        float3 h = importance_sample_ggx(xi, alpha, n);
        float3 l = normalize(2.0 * dot(v, h) * h - v);
        float nol = max(dot(n, l), 0.0);
        float nah = max(dot(n, h), 0.0);
        float pdf = d_ggx(nah, alpha) * nah / (4.0 * max(dot(v, h), 1e-4)) + 1e-4;
        float sample_weight = nol / (pdf * float(SAMPLE_COUNT) + 1e-4);
        sum += source.SampleLevel(source_sampler, l, 0.0).rgb * sample_weight;
        weight += sample_weight;
    }
    return float4(sum / max(weight, 1e-4), 1.0);
}
