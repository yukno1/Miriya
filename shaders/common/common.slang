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
