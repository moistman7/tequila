// Share the noisy estimate within a 2x2 quad, never the stock image. The
// caller reconverges all lanes (including padding and sky) before the reads.
// xyz = receiver normal, w = linear depth, zero for inactive lanes.
float ContactWeight(float4 a, float4 b) {
    float normal = saturate((dot(a.xyz, b.xyz) - 0.9) * 10.0);
    float depth = saturate(1.0 - abs(a.w - b.w) / max(0.01, 0.02 * min(a.w, b.w)));
    return normal * depth;
}

// rgb is the added bounce, w the multiplier on this pixel's own stock GI.
float4 FilterContact(float4 surface, float4 estimate) {
    float x = 0.5 * ContactWeight(surface, QuadReadAcrossX(surface));
    float y = 0.5 * ContactWeight(surface, QuadReadAcrossY(surface));
    float d = 0.25 * ContactWeight(surface, QuadReadAcrossDiagonal(surface));
    return (estimate + x * QuadReadAcrossX(estimate) + y * QuadReadAcrossY(estimate)
            + d * QuadReadAcrossDiagonal(estimate)) / (1.0 + x + y + d);
}
