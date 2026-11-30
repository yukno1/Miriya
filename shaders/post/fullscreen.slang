// 后处理公共全屏三角形顶点入口（M5 批次 D）。
// 静态 3 顶点由 Rust 侧提供，避免 SV_VertexID 在 naga 中触发 DrawParameters capability。

struct VertexInput
{
    [[vk::location(0)]] float2 position : POSITION;
};

struct VertexOutput
{
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

[shader("vertex")]
VertexOutput vertexMain(VertexInput input)
{
    VertexOutput output;
    output.position = float4(input.position, 0.0, 1.0);
    output.uv = input.position * 0.5 + 0.5;
    return output;
}
