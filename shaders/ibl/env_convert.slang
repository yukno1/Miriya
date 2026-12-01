// M5 批次 E：equirect HDR → cubemap 面（一次性预计算）。
// 单 .spv 多入口（-fvk-use-entrypoint-name）：vertexMain / fragmentMain。

#include "../common/common.slang"
#include "../post/fullscreen.slang"

struct IblPassUbo
{
    float4 params; // x = cube face 0..5
};

[[vk::binding(0, 0)]] ConstantBuffer<IblPassUbo> pass;
[[vk::binding(1, 0)]] Texture2D<float4> source;
[[vk::binding(2, 0)]] SamplerState source_sampler;

[shader("fragment")]
float4 fragmentMain(VertexOutput input) : SV_Target
{
    uint face = uint(pass.params.x + 0.5);
    float3 direction = cube_direction(face, input.uv);
    float2 uv = dir_to_equirect_uv(direction);
    return float4(source.SampleLevel(source_sampler, uv, 0.0).rgb, 1.0);
}
