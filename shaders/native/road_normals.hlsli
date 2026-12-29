// VK v0.9.2, adapted to Native's live sampler settings. With a footprint
// of one texel along each axis, the unclamped LOD is the sampler bias.
// Use pixel parity to avoid precision loss at high screen coordinates.
float roadNormalScale(Texture2D<float4> tex, SamplerState state, uint2 size, uint2 pixel)
{
    float2 probe = float2(pixel & 1u) / float2(max(size, 1u));
    float bias = tex.CalculateLevelOfDetailUnclamped(state, probe);
    return all(size > 0u) ? exp2(clamp(-bias, 0.0f, 2.0f)) : 1.0f;
}

// Both parallax UV pairs must still be live in every lane of the quad.
float4 roadGradients(float2 uv, float scale)
{
    return float4(ddx_fine(uv), ddy_fine(uv)) * scale;
}
