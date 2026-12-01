// M5 批次 E：漫反射辐照度 cubemap 卷积（32²，一次性预计算）。
// 余弦加权重要性采样：pdf = cos(theta)/PI，除以 PI 的积分等价于样本平均。

#include "../common/common.slang"
#include "../post/fullscreen.slang"

struct IblPassUbo
{
    float4 params; // x = cube face 0..5
};

[[vk::binding(0, 0)]] ConstantBuffer<IblPassUbo> pass;
[[vk::binding(1, 0)]] TextureCube<float4> source;
[[vk::binding(2, 0)]] SamplerState source_sampler;

static const uint SAMPLE_COUNT = 64u;

[shader("fragment")]
float4 fragmentMain(VertexOutput input) : SV_Target
{
    uint face = uint(pass.params.x + 0.5);
    float3 n = cube_direction(face, input.uv);
    float3 up = abs(n.z) < 0.999 ? float3(0.0, 0.0, 1.0) : float3(0.0, 1.0, 0.0);
    float3 tangent = normalize(cross(up, n));
    float3 bitangent = cross(n, tangent);

    float3 irradiance = float3(0.0, 0.0, 0.0);
    for (uint i = 0u; i < SAMPLE_COUNT; ++i)
    {
        float u = (float(i) + 0.5) / float(SAMPLE_COUNT);
        float v = frac(float(i) * 0.61803398875 + 0.5);
        float phi = 2.0 * PI * u;
        float cos_theta = sqrt(max(0.0, 1.0 - v));
        float sin_theta = sqrt(v);
        float3 wi = normalize(tangent * (cos(phi) * sin_theta)
            + bitangent * (sin(phi) * sin_theta) + n * cos_theta);
        irradiance += source.SampleLevel(source_sampler, wi, 0.0).rgb;
    }
    return float4(irradiance / float(SAMPLE_COUNT), 1.0);
}
