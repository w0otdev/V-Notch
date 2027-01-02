// D3D11 capture crop, rotation correction and Dual-Kawase passes.
// The refraction body is appended from LiquidGlassRefraction.hlsl at build time.
Texture2D sourceTexture : register(t0);
Texture2D detailTexture : register(t1);
SamplerState linearSampler : register(s0);
cbuffer GlassConstants : register(b0)
{
    float4 lens[32];
    float4 cropRect;       // monitor-local physical pixels
    float4 desktopInfo;    // upright monitor width, height, DXGI rotation, preserve sRGB
    float4 passInfo;       // inverse active input width/height, Kawase offset, blend
    float4 sourceRegion;   // active/capacity ratio, half texel in capacity space
    float4 detailRegion;
};
// Animation edge bleed in pixels, packed in the unused .y of the notchW register.
#define GLASS_BLEED lens[2].y
// The native renderer resolves the configured blur before drawing the lens.
#define GLASS_PREFILTERED_BACKDROP 1
float4 sampleSource(float2 uv) { return sourceTexture.Sample(linearSampler, clamp(uv * sourceRegion.xy, sourceRegion.zw, sourceRegion.xy - sourceRegion.zw)); }
float4 sampleDetail(float2 uv) { return detailTexture.Sample(linearSampler, clamp(uv * detailRegion.xy, detailRegion.zw, detailRegion.xy - detailRegion.zw)); }
struct VertexOutput { float4 position : SV_Position; float2 uv : TEXCOORD0; };
float3 srgbToLinear(float3 c) { return lerp(c / 12.92, pow(max((c + 0.055) / 1.055, 0.0), 2.4), step(0.04045, c)); }
float3 linearToSrgb(float3 c) { return lerp(c * 12.92, 1.055 * pow(max(c, 0), 1.0 / 2.4) - 0.055, step(0.0031308, c)); }
VertexOutput fullscreenVs(uint id : SV_VertexID)
{
    VertexOutput o;
    o.uv = float2((id << 1) & 2, id & 2);
    o.position = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}
float4 cropPs(VertexOutput i) : SV_Target
{
    // Clamp in upright desktop space before undoing the output rotation.
    float2 p = clamp(cropRect.xy + i.uv * cropRect.zw, 0.5, desktopInfo.xy - 0.5);
    float2 uv = p / desktopInfo.xy;
    if (desktopInfo.z == 2) uv = float2(uv.y, 1 - uv.x);
    else if (desktopInfo.z == 3) uv = 1 - uv;
    else if (desktopInfo.z == 4) uv = float2(1 - uv.y, uv.x);
    float3 color = sampleSource(uv).rgb;
    [branch] if (desktopInfo.w > 0) return float4(color, 1);
    return float4(srgbToLinear(color), 1);
}
float4 downPs(VertexOutput i) : SV_Target
{
    float2 d = passInfo.xy * passInfo.z;
    float4 s = sampleSource(i.uv) * 4;
    s += sampleSource(i.uv + float2(-d.x, -d.y));
    s += sampleSource(i.uv + float2( d.x, -d.y));
    s += sampleSource(i.uv + float2(-d.x,  d.y));
    s += sampleSource(i.uv + d);
    return s / 8;
}
float4 upSample(VertexOutput i)
{
    float2 texel = passInfo.xy;
    float2 p = i.uv / texel - 0.5;
    float2 f = frac(p);
    float2 g = 1.0 - f;
    float2 w0 = g * g * g / 6.0;
    float2 w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    float2 w3 = f * f * f / 6.0;
    float2 right = 1.0 - w0 - w1;
    float2 lo = (floor(p) + 0.5 - w0 / (w0 + w1)) * texel;
    float2 hi = (floor(p) + 1.5 + w3 / right) * texel;
    float4 upper = lerp(sampleSource(lo), sampleSource(float2(hi.x, lo.y)), right.x);
    float4 lower = lerp(sampleSource(float2(lo.x, hi.y)), sampleSource(hi), right.x);
    float4 filtered = lerp(upper, lower, right.y);
    return lerp(sampleDetail(i.uv), filtered, passInfo.w);
}
float4 upPs(VertexOutput i) : SV_Target { return upSample(i); }
float4 ditheredSrgb(float3 linearColor, float2 position)
{
    float3 c = linearToSrgb(linearColor);
    // Stable sub-LSB dither masks quantization in smooth, dark gradients.
    float dither = (frac(52.9829189 * frac(dot(position + cropRect.xy, float2(0.06711056, 0.00583715)))) - 0.5) / 255;
    return float4(saturate(c + dither), 1);
}
float4 resolvePs(VertexOutput i) : SV_Target { return ditheredSrgb(sampleSource(i.uv).rgb, i.position.xy); }
// Final up pass and resolve in one draw: skips a full-resolution FP16 write+read.
float4 upResolvePs(VertexOutput i) : SV_Target { return ditheredSrgb(upSample(i).rgb, i.position.xy); }
float4 copyPs(VertexOutput i) : SV_Target { return sampleSource(i.uv); }

// GPU window composition: reject empty/transparent WGC frames without readback.
float4 opaqueWindowPs(VertexOutput i) : SV_Target
{
    float2 uv = (cropRect.xy + i.uv * cropRect.zw) / desktopInfo.xy;
    float4 pixel = sourceTexture.Sample(linearSampler, uv);
    clip(pixel.a - 0.999);
    return float4(pixel.rgb, 1);
}
