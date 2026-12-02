// Miriya 共用 PBR 函数（M5 批次 B）。
// 第一版只被 wgpu 专用变体 pbr_wgpu.slang 使用；Vulkan 回退路径继续用旧 pbr.slang。
// 待 Vulkan 恢复新特性开发后，两个变体应收敛回单一着色器源（ADR-0011 / M5 计划 §9）。

static const float PI = 3.14159265358979323846;

// GGX/Trowbridge-Reitz 法线分布。
float d_ggx(float noh, float alpha)
{
    float a2 = alpha * alpha;
    float d = noh * noh * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

// Schlick-GGX 可见性（UE 移动端近似：k = alpha / 2）。
float visibility_smith(float nov, float nol, float alpha)
{
    float k = alpha * 0.5;
    float g_v = nov / (nov * (1.0 - k) + k);
    float g_l = nol / (nol * (1.0 - k) + k);
    return g_v * g_l;
}

// Schlick 菲涅尔；f0 = 电介质 0.04 与金属 base_color 按金属度插值。
float3 fresnel_schlick(float vog, float3 f0)
{
    return f0 + (1.0 - f0) * pow(1.0 - vog, 5.0);
}

// M5 批次 F 级联阴影 UBO（set 4 binding 0，288 B）。std140 布局与 frame.rs
// shadow_ubo_bytes 一一对应：4 × mat4 + split_far[4] + params（enabled/bias/normal_bias/texel）。
struct ShadowUbo
{
    float4x4 light_view_proj[4];
    float4 split_far;
    float4 params;
};

// 按视空间选择级联；返回 0..3，超出最后一级仍钳制到最后一级。
uint shadow_cascade_index(float view_depth, float4 split_far)
{
    uint index = 0u;
    for (uint i = 0u; i < 4u; ++i)
    {
        if (view_depth > split_far[i])
            index = i + 1u;
    }
    return min(index, 3u);
}

// 3×3 PCF：comparison sampler 由 wgpu 以 CompareFunction::LessEqual 创建。
float shadow_pcf3(
    Texture2D<float> map0,
    Texture2D<float> map1,
    Texture2D<float> map2,
    Texture2D<float> map3,
    SamplerComparisonState shadow_sampler,
    uint cascade,
    float2 uv,
    float compare_depth,
    float texel)
{
    float sum = 0.0;
    for (int y = -1; y <= 1; ++y)
    {
        for (int x = -1; x <= 1; ++x)
        {
            float2 offset = float2(float(x), float(y)) * texel;
            if (cascade == 0u)
                sum += map0.SampleCmpLevelZero(shadow_sampler, uv + offset, compare_depth);
            else if (cascade == 1u)
                sum += map1.SampleCmpLevelZero(shadow_sampler, uv + offset, compare_depth);
            else if (cascade == 2u)
                sum += map2.SampleCmpLevelZero(shadow_sampler, uv + offset, compare_depth);
            else
                sum += map3.SampleCmpLevelZero(shadow_sampler, uv + offset, compare_depth);
        }
    }
    return sum / 9.0;
}

// ACES filmic 色调映射（M5 批次 C）：输入线性 HDR，输出线性显示值。
// surface 为 sRGB 时由硬件完成线性→sRGB 转换，这里不做 gamma，避免双重转换。
float3 aces_filmic(float3 x)
{
    static const float A = 2.51;
    static const float B = 0.03;
    static const float C = 2.43;
    static const float D = 0.59;
    static const float E = 0.14;
    return saturate((x * (A * x + B)) / (x * (C * x + D) + E));
}

// 无 IBL 时的固定半球环境项（Z 轴向上，天空偏冷/地面偏暖）。
float3 hemisphere_ambient(float3 n, float3 base_color, float3 f0, float metallic)
{
    static const float3 AMBIENT_SKY = float3(0.14, 0.16, 0.20);
    static const float3 AMBIENT_GROUND = float3(0.09, 0.07, 0.06);
    float up = n.z * 0.5 + 0.5;
    return lerp(AMBIENT_GROUND, AMBIENT_SKY, up) * lerp(base_color, f0, metallic);
}

// M5 批次 E：Z-up 的 cubemap 面方向，env_convert / 卷积 / PBR 采样共用同一约定。
// 面序：+X, -X, +Y, -Y, +Z, -Z（与 wgpu cube view 的 array layer 一一对应）。
float3 cube_direction(uint face, float2 uv)
{
    float2 p = uv * 2.0 - 1.0;
    if (face == 0u) return normalize(float3(1.0, p.x, p.y));
    if (face == 1u) return normalize(float3(-1.0, -p.x, p.y));
    if (face == 2u) return normalize(float3(p.x, 1.0, p.y));
    if (face == 3u) return normalize(float3(-p.x, -1.0, p.y));
    if (face == 4u) return normalize(float3(p.x, p.y, 1.0));
    return normalize(float3(-p.x, p.y, -1.0));
}

// equirect 采样坐标：v=0 对应 +Z 天顶，与 HDR fixture 的行序一致。
float2 dir_to_equirect_uv(float3 direction)
{
    float3 d = normalize(direction);
    return float2(atan2(d.y, d.x) / (2.0 * PI) + 0.5, acos(clamp(d.z, -1.0, 1.0)) / PI);
}

// GGX 重要性采样（局部空间法线 +Z）；xi 为两个 [0,1) 随机数。
float3 importance_sample_ggx(float2 xi, float alpha, float3 n)
{
    float phi = 2.0 * PI * xi.x;
    float cos_theta = sqrt((1.0 - xi.y) / (1.0 + (alpha * alpha - 1.0) * xi.y));
    float sin_theta = sqrt(max(0.0, 1.0 - cos_theta * cos_theta));
    float3 h = float3(cos(phi) * sin_theta, sin(phi) * sin_theta, cos_theta);
    float3 up = abs(n.z) < 0.999 ? float3(0.0, 0.0, 1.0) : float3(0.0, 1.0, 0.0);
    float3 tangent = normalize(cross(up, n));
    float3 bitangent = cross(n, tangent);
    return normalize(tangent * h.x + bitangent * h.y + n * h.z);
}

// 粗糙度感知的 Schlick 菲涅尔（split-sum IBL 使用）。
float3 fresnel_schlick_roughness(float vog, float3 f0, float roughness)
{
    float factor = pow(1.0 - vog, 5.0) * (1.0 - roughness);
    return f0 + (max(float3(1.0, 1.0, 1.0) - f0, f0) - f0) * factor;
}
