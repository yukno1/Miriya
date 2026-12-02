// M5 批次 F：CSM depth-only 阴影 pass（wgpu 路径）。
// 与 pbr_wgpu.slang 共用 ShadowUbo 布局（common.slang），set 0 binding 0；
// push constants 复用 80 B，tint.x 为级联索引。无 fragment 阶段，只写 Depth32Float。

#include "../common/common.slang"

struct VertexInput
{
    [[vk::location(0)]] float3 position : POSITION;
    [[vk::location(1)]] float3 color : COLOR0;
    [[vk::location(2)]] float3 normal : NORMAL;
};

struct PushConstants
{
    float4x4 model;
    float4 tint;
};

[[vk::binding(0, 0)]]
ConstantBuffer<ShadowUbo> shadow;

[[vk::push_constant]]
PushConstants pc;

[shader("vertex")]
float4 vertexMain(VertexInput input) : SV_Position
{
    uint cascade = min(uint(pc.tint.x), 3u);
    float4 world = mul(pc.model, float4(input.position, 1.0));
    return mul(shadow.light_view_proj[cascade], world);
}
