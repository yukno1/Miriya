// M5 批次 E：split-sum BRDF 积分 LUT（512²，R=scale, G=bias，一次性预计算）。

#include "../common/common.slang"
#include "../post/fullscreen.slang"

struct IblPassUbo
{
    float4 params;
};

[[vk::binding(0, 0)]] ConstantBuffer<IblPassUbo> pass;

static const uint SAMPLE_COUNT = 64u;

[shader("fragment")]
float4 fragmentMain(VertexOutput input) : SV_Target
{
    float nov = clamp(input.uv.x, 1e-4, 1.0);
    float roughness = clamp(input.uv.y + pass.params.w * 0.0, 0.02, 1.0);
    float alpha = roughness * roughness;
    float3 n = float3(0.0, 0.0, 1.0);
    float3 v = float3(sqrt(max(0.0, 1.0 - nov * nov)), 0.0, nov);

    float scale = 0.0;
    float bias = 0.0;
    for (uint i = 0u; i < SAMPLE_COUNT; ++i)
    {
        float2 xi = float2((float(i) + 0.5) / float(SAMPLE_COUNT),
            frac(float(i) * 0.61803398875 + 0.5));
        float3 h = importance_sample_ggx(xi, alpha, n);
        float3 l = normalize(2.0 * dot(v, h) * h - v);
        float nol = max(l.z, 0.0);
        float noh = max(h.z, 0.0);
        float voh = max(dot(v, h), 0.0);
        if (nol > 0.0)
        {
            float visibility = visibility_smith(nov, nol, alpha);
            float gvis = visibility * voh / max(noh * nol, 1e-4);
            float fc = pow(1.0 - voh, 5.0);
            scale += (1.0 - fc) * gvis;
            bias += fc * gvis;
        }
    }
    return float4(scale / float(SAMPLE_COUNT), bias / float(SAMPLE_COUNT), 0.0, 1.0);
}
