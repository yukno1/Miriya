// wgpu 专用 PBR 变体（M5 批次 B）：set 1 纹理采样 + set 2 多光源。
// Vulkan 回退路径继续使用 pbr.slang（批次 A 功能水平）；本变体待 Vulkan 恢复开发后收敛。
// 单 .spv 多入口（-fvk-use-entrypoint-name）：vertexMain / fragmentMain。
//
// 布局契约（与 crates/mir-render/src 一一对应，修改须同步）：
// - Vertex：position@0 / color@1 / normal@2，stride 36（mesh.rs）
// - CameraUbo：set 0 binding 0，std140：view_proj（0…63）+ camera_position（64…75），80 B
// - MaterialUbo：set 1 binding 0，std140：base_color（0…15）/ metallic（16）/
//   roughness（20）/ emissive（32…43），48 B（material.rs MaterialData 前 48 B）
// - 纹理：set 1 binding 1/2/3 = albedo / normal / metallic-roughness
// - 采样器：set 1 binding 4/5/6（显式独立绑定，避免 combined sampler 的绑定歧义）
// - LightsUbo：set 2 binding 0，16 B 头 + 8 × 64 B，共 528 B（frame.rs lights_ubo_bytes）
// - IBL：set 3 binding 0/1 = irradiance / prefiltered cubemap，binding 2 = BRDF LUT，
//   binding 3 = sampler，binding 4 = IblUbo（x enabled / y intensity / z maxMip / w pad）
// - CSM：set 4 binding 0 = ShadowUbo，binding 1..4 = 4 张 Depth32Float 阴影图，
//   binding 5 = comparison sampler（M5 批次 F，见 common.slang）
// - PushConstants：model（64 B）+ tint（16 B），80 B

#include "../common/common.slang"

struct VertexInput
{
    [[vk::location(0)]] float3 position : POSITION;
    [[vk::location(1)]] float3 color : COLOR0;
    [[vk::location(2)]] float3 normal : NORMAL;
};

struct VertexOutput
{
    float4 position : SV_Position;
    float3 world_pos : TEXCOORD0;
    float3 normal : TEXCOORD1;
    float3 color : TEXCOORD2;
};

struct CameraUbo
{
    float4x4 view_proj;
    float3 camera_position;
};

[[vk::binding(0, 0)]]
ConstantBuffer<CameraUbo> camera;

struct MaterialUbo
{
    float4 base_color;
    float metallic;
    float roughness;
    float3 emissive;
};

[[vk::binding(0, 1)]]
ConstantBuffer<MaterialUbo> material;

[[vk::binding(1, 1)]] Texture2D<float4> albedo_tex;
[[vk::binding(2, 1)]] Texture2D<float4> normal_tex;
[[vk::binding(3, 1)]] Texture2D<float4> metallic_roughness_tex;
[[vk::binding(4, 1)]] SamplerState albedo_sampler;
[[vk::binding(5, 1)]] SamplerState normal_sampler;
[[vk::binding(6, 1)]] SamplerState metallic_roughness_sampler;

// std140 显式用 float4/uint4 固定 64 B 步长；与 frame.rs 的字节写入一一对应。
struct LightGpu
{
    uint4 header;             // x = LightKind（0 方向光 / 1 点光），yzw 为对齐占位
    float4 direction;         // xyz = 指向光源的世界系方向
    float4 position;          // xyz = 点光世界坐标（厘米）
    float4 color_intensity;   // rgb = 线性光色，a = 光强
};

struct LightsUbo
{
    uint4 count_pad;          // x = 本帧光源数（≤ 8）
    LightGpu lights[8];
};

[[vk::binding(0, 2)]]
ConstantBuffer<LightsUbo> lights;

struct IblUbo
{
    float4 params; // x = enabled, y = intensity, z = prefiltered max mip, w = pad
};

[[vk::binding(0, 3)]] TextureCube<float4> irradiance_tex;
[[vk::binding(1, 3)]] TextureCube<float4> prefiltered_tex;
[[vk::binding(2, 3)]] Texture2D<float4> brdf_lut;
[[vk::binding(3, 3)]] SamplerState ibl_sampler;
[[vk::binding(4, 3)]] ConstantBuffer<IblUbo> ibl;

[[vk::binding(0, 4)]] ConstantBuffer<ShadowUbo> shadow;
[[vk::binding(1, 4)]] Texture2D<float> shadow_map0;
[[vk::binding(2, 4)]] Texture2D<float> shadow_map1;
[[vk::binding(3, 4)]] Texture2D<float> shadow_map2;
[[vk::binding(4, 4)]] Texture2D<float> shadow_map3;
[[vk::binding(5, 4)]] SamplerComparisonState shadow_sampler;

struct PushConstants
{
    float4x4 model;
    float4 tint;
};

[[vk::push_constant]]
PushConstants pc;

[shader("vertex")]
VertexOutput vertexMain(VertexInput input)
{
    VertexOutput output;
    float4 world = mul(pc.model, float4(input.position, 1.0));
    output.position = mul(camera.view_proj, world);
    output.world_pos = world.xyz;
    // TRS 均匀缩放下 mat3(model) 变换后归一化即可恢复单位法线。
    output.normal = normalize(mul(pc.model, float4(input.normal, 0.0)).xyz);
    output.color = input.color;
    return output;
}

[shader("fragment")]
float4 fragmentMain(VertexOutput input) : SV_Target
{
    // M2 Vertex 无 UV：用世界坐标做平面投影（批次 G 接入 glTF UV 后替换）。
    float2 uv = input.world_pos.xy * 0.25 + input.world_pos.z * 0.05;
    float3 albedo_map = albedo_tex.Sample(albedo_sampler, uv).rgb;
    float3 normal_map = normal_tex.Sample(normal_sampler, uv).rgb * 2.0 - 1.0;
    float2 mr_map = metallic_roughness_tex.Sample(metallic_roughness_sampler, uv).gb;

    float3 n = normalize(input.normal);
    // 无切线空间的近似：默认平面法线 (0,0,1) 的 xy 为 0，不改变原法线。
    n = normalize(n + float3(normal_map.xy, 0.0) * 0.5);
    float3 v = normalize(camera.camera_position - input.world_pos);

    float metallic = material.metallic * mr_map.y;
    float roughness = saturate(material.roughness * mr_map.x);
    float alpha = roughness * roughness;

    float3 base_color = material.base_color.rgb * input.color * pc.tint.rgb * albedo_map;
    float3 f0 = lerp(float3(0.04, 0.04, 0.04), base_color, metallic);

    float nov = max(dot(n, v), 1e-4);

    // M5 批次 F：计算方向光的级联阴影可见性；点光不参与阴影。
    float shadow_visibility = 1.0;
    // SV_Position.w 在片元阶段不保证是视空间深度；用世界距离选级联更可靠。
    float view_depth = distance(camera.camera_position, input.world_pos);
    if (shadow.params.x > 0.5)
    {
        uint cascade = shadow_cascade_index(view_depth, shadow.split_far);
        float3 shadow_world = input.world_pos + n * shadow.params.z;
        float4 light_clip = mul(shadow.light_view_proj[cascade], float4(shadow_world, 1.0));
        float3 light_ndc = light_clip.xyz / max(light_clip.w, 1e-4);
        float2 shadow_uv = light_ndc.xy * 0.5 + 0.5;
        bool inside = shadow_uv.x >= 0.0 && shadow_uv.x <= 1.0
            && shadow_uv.y >= 0.0 && shadow_uv.y <= 1.0
            && light_ndc.z >= 0.0 && light_ndc.z <= 1.0;
        if (inside)
        {
            shadow_visibility = shadow_pcf3(
                shadow_map0, shadow_map1, shadow_map2, shadow_map3,
                shadow_sampler, cascade, shadow_uv, light_ndc.z - shadow.params.y,
                shadow.params.w);
            // 临近 split 时与下一级混合，避免硬切换造成 banding。
            if (cascade < 3u)
            {
                float4 next_clip =
                    mul(shadow.light_view_proj[cascade + 1u], float4(shadow_world, 1.0));
                float3 next_ndc = next_clip.xyz / max(next_clip.w, 1e-4);
                float2 next_uv = next_ndc.xy * 0.5 + 0.5;
                bool next_inside = next_uv.x >= 0.0 && next_uv.x <= 1.0
                    && next_uv.y >= 0.0 && next_uv.y <= 1.0
                    && next_ndc.z >= 0.0 && next_ndc.z <= 1.0;
                if (next_inside)
                {
                    float next_visibility = shadow_pcf3(
                        shadow_map0, shadow_map1, shadow_map2, shadow_map3,
                        shadow_sampler, cascade + 1u, next_uv,
                        next_ndc.z - shadow.params.y, shadow.params.w);
                    float split = shadow.split_far[cascade];
                    float blend = smoothstep(split * 0.85, split, view_depth);
                    shadow_visibility = lerp(shadow_visibility, next_visibility, blend);
                }
            }
        }
    }

    uint count = min(lights.count_pad.x, 8u);
    float3 direct = float3(0.0, 0.0, 0.0);
    for (uint i = 0u; i < 8u; ++i)
    {
        if (i >= count)
            break;

        LightGpu light = lights.lights[i];
        float3 l;
        float attenuation = 1.0;
        if (light.header.x == 0u)
        {
            l = normalize(light.direction.xyz);
        }
        else
        {
            float3 delta = light.position.xyz - input.world_pos;
            float distance = max(length(delta), 1.0);
            l = delta / distance;
            // 世界单位为厘米：二次衰减按 100 cm 归一化，避免近距离爆亮。
            float normalized = distance / 100.0;
            attenuation = 1.0 / (1.0 + normalized * normalized);
        }

        float3 h = normalize(v + l);
        float nol = max(dot(n, l), 0.0);
        float noh = max(dot(n, h), 0.0);
        float vog = max(dot(v, h), 0.0);
        float3 diffuse = base_color / PI * (1.0 - metallic);
        float3 specular = d_ggx(noh, alpha)
            * visibility_smith(nov, nol, alpha)
            * fresnel_schlick(vog, f0);
        float light_visibility = light.header.x == 0u ? shadow_visibility : 1.0;
        direct += (diffuse + specular)
            * light.color_intensity.rgb
            * light.color_intensity.a
            * attenuation
            * nol
            * light_visibility;
    }

    float3 ambient;
    if (ibl.params.x > 0.5)
    {
        float3 reflection = reflect(-v, n);
        float3 irradiance = irradiance_tex.SampleLevel(ibl_sampler, n, 0.0).rgb;
        float3 prefiltered = prefiltered_tex.SampleLevel(
            ibl_sampler, reflection, roughness * ibl.params.z).rgb;
        float2 brdf = brdf_lut.Sample(ibl_sampler, float2(nov, roughness)).rg;
        float3 fresnel = fresnel_schlick_roughness(nov, f0, roughness);
        float3 diffuse_weight = (1.0 - fresnel) * (1.0 - metallic);
        ambient = (irradiance * base_color * diffuse_weight
            + prefiltered * (fresnel * brdf.x + brdf.y)) * ibl.params.y;
    }
    else
    {
        ambient = hemisphere_ambient(n, base_color, f0, metallic);
    }
    float3 color = direct + ambient + material.emissive;
    // alpha 写入视空间线性深度（clip.w = view z），供 M5 批次 D 的 SSAO 重建位置。
    return float4(color, input.position.w);
}
