// A picture made large evenly, for the few that Ray Reconstruction has no surfaces for.
// From Tequila's crates/larp-gpu/src/dlss/menu.rs, after VODKA #4251 (GPL-3.0-or-later).
//
//   dxc -T cs_6_0 -E main -Fo plain.dxil plain.hlsl
cbuffer Params : register(b0) {
    uint g_width;
    uint g_height;
    uint g_src_width;
    uint g_src_height;
};

Texture2D<float4> g_src : register(t0);
RWTexture2D<float4> g_dst : register(u0);

float4 at(int2 p) {
    int2 q = clamp(p, int2(0, 0), int2((int)g_src_width - 1, (int)g_src_height - 1));
    float4 c = g_src.Load(int3(q, 0));
    // A NaN or infinity stays out of the picture. (An infinity held to 65000
    // would be a number like any other, and the engine's bloom spreads it.)
    return float4(
        (c.r > 0.0 && isfinite(c.r)) ? min(c.r, 65000.0) : 0.0,
        (c.g > 0.0 && isfinite(c.g)) ? min(c.g, 65000.0) : 0.0,
        (c.b > 0.0 && isfinite(c.b)) ? min(c.b, 65000.0) : 0.0,
        saturate(c.a));
}

[numthreads(8, 8, 1)]
void main(uint3 tid : SV_DispatchThreadID) {
    if (tid.x >= g_width || tid.y >= g_height) {
        return;
    }
    float2 p = (float2(tid.xy) + 0.5) * float2(g_src_width, g_src_height) / float2(g_width, g_height) - 0.5;
    int2 i = int2(floor(p));
    float2 f = p - float2(i);
    float4 top = lerp(at(i), at(i + int2(1, 0)), f.x);
    float4 bottom = lerp(at(i + int2(0, 1)), at(i + int2(1, 1)), f.x);
    g_dst[tid.xy] = lerp(top, bottom, f.y);
}
