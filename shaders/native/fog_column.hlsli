// One wave visits four screen tiles at eight depths each. The packed
// a3d1a26ad0c8c2cd stores depth in LDS from lanes 0..3 and reads it from
// all 32 without a barrier. A stale low value can cull a whole column,
// leaving FLT_MAX in the maps that 690e2883f9dd25d8 uses for two 8x4 tiles.
// Keep all lanes active at the broadcast, including padded edge tiles.
float columnDepth(Texture2D<float4> depths, uint2 group, uint lane, out uint2 tile)
{
    tile = 2u * group + uint2(lane & 1u, (lane >> 1u) & 1u);
    float depth = 0.0f;
    if (lane < 4u)
        depth = depths.Load(int3(tile, 0)).x;
    return WaveReadLaneAt(depth, lane & 3u);
}
