#ifndef GLASS_PREFILTERED_BACKDROP
sampler2D input : register(s0);
// Credits to OverShifted for the Liquid Glass Effect (https://github.com/OverShifted/LiquidGlass)
// Geometry & Dimensions
float srcW               : register(c0);
float srcH               : register(c1);
float notchW             : register(c2);
float notchH             : register(c3);
float offX               : register(c4);
float offY               : register(c5);
float bottomCornerR      : register(c6);
float topCornerR         : register(c7);

// OverShifted LiquidGlass Core Parameters
float powerFactor        : register(c8);  // u_powerFactor (squircle power, e.g. 3.0)
float u_a                : register(c9);  // exponential offset a (0.7)
float u_b                : register(c10); // exponential amplitude b (2.3)
float u_c                : register(c11); // base scale c (5.2)
float u_d                : register(c12); // exponential rate d (6.9)
float u_fPower           : register(c13); // refraction power (1.0..3.0)
float u_noise            : register(c14); // film noise grain (0.05..0.15)
float u_glowWeight       : register(c15); // directional specular glow weight (0.30)
float u_glowBias         : register(c16); // glow bias (0.0)
float u_glowEdge0        : register(c17); // glow edge start (0.06)
float blurRadius         : register(c18); // single-pass backdrop Gaussian blur radius in pixels (0..28)

// Material & Optical Appearance
float u_chroma           : register(c19); // chromatic aberration amount
float satFactor          : register(c20); // saturation multiplier (1.0 = normal)
float brightAdd          : register(c21); // brightness offset (0.0 = normal)

// Pointer & Lighting Interaction
float pointerX           : register(c22); // pointer X in notch (0..1)
float pointerY           : register(c23); // pointer Y in notch (0..1)
float pointerActive      : register(c24); // hover/touch active: 0..1
float pressAmount        : register(c25); // pressed state: 0..1
float highlightStrength  : register(c26); // interactive highlight multiplier
float flexStrength       : register(c27); // touch displacement flex in pixels
float lightX             : register(c28); // light source X
float lightY             : register(c29); // light source Y
float edgeBend           : register(c30); // edge refraction intensity multiplier
float bevelMode          : register(c31); // 0 = standard continuous lens, 1 = broad bevel

static const float M_E = 2.718281828459045;
#endif

float2 safeNormalize(float2 v)
{
    float lenSq = dot(v, v);
    if (lenSq < 0.000001)
        return float2(0.0, -1.0);
    return v * rsqrt(lenSq);
}

float luminance(float3 col)
{
    return dot(col, float3(0.299, 0.587, 0.114));
}

float smoother01(float x)
{
    x = saturate(x);
    return x * x * x * (x * (x * 6.0 - 15.0) + 10.0);
}

// Pseudo-random noise for physical glass grain (OverShifted rand formula)
float rand(float2 co)
{
    return frac(sin(dot(co, float2(12.9898, 78.233))) * 43758.5453);
}

// Fast directional Glass Glow Rim: exact analytical expansion of sin(atan2(y, x) - 0.5)
// Eliminates heavy atan2 and sin transcendental operations.
float directionalGlow(float2 p)
{
    float lenSq = dot(p, p);
    if (lenSq < 0.000001) return 0.0;
    return (p.y * 0.87758256 - p.x * 0.47942554) * rsqrt(lenSq);
}

// Smooth Continuous Island Distance Field: Returns (insideDistPixels, inwardNormal.x, inwardNormal.y)
float3 notchDistanceField(
    float2 localPos,
    float2 halfSize,
    float topRadius,
    float bottomRadius,
    float nPower)
{
    float px = abs(localPos.x);
    float py = localPos.y;

    float maxRadius = min(halfSize.x, halfSize.y);
    topRadius = clamp(topRadius, 0.0, maxRadius);
    bottomRadius = clamp(bottomRadius, 0.0, maxRadius);

    float r = py < 0.0 ? topRadius : bottomRadius;
    float qx = px - (halfSize.x - r);
    float qy = (py < 0.0 ? -py : py) - (halfSize.y - r);

    float sdf = 0.0;
    float2 d = float2(0.0, 0.0);

    if (qx > 0.0 && qy > 0.0)
    {
        // Corner quadrant: evaluate continuous superellipse metric Ln
        if (abs(nPower - 2.0) < 0.01)
        {
            float lenN = sqrt(qx * qx + qy * qy);
            sdf = lenN - r;
            d = float2(qx, qy * (py < 0.0 ? -1.0 : 1.0));
        }
        else if (abs(nPower - 3.0) < 0.01)
        {
            float qx_3 = qx * qx * qx;
            float qy_3 = qy * qy * qy;
            float lenN = pow(max(qx_3 + qy_3, 0.0001), 0.33333333);
            sdf = lenN - r;
            d = float2(qx * qx, qy * qy * (py < 0.0 ? -1.0 : 1.0));
        }
        else
        {
            float qx_n = pow(max(qx, 0.0001), nPower);
            float qy_n = pow(max(qy, 0.0001), nPower);
            float lenN = pow(qx_n + qy_n, 1.0 / nPower);
            sdf = lenN - r;
            d = float2(pow(max(qx, 0.0001), nPower - 1.0), pow(max(qy, 0.0001), nPower - 1.0) * (py < 0.0 ? -1.0 : 1.0));
        }
    }
    else if (qx > 0.0)
    {
        // Vertical side segment (between top & bottom corners)
        sdf = qx - r;
        d = float2(1.0, 0.0);
    }
    else if (qy > 0.0)
    {
        // Top / Bottom horizontal flat segment
        sdf = qy - r;
        d = float2(0.0, py < 0.0 ? -1.0 : 1.0);
    }
    else
    {
        // Inside central rect core: blend smoothly across corner miter to avoid 90-degree normal step when topRadius == 0
        float dX = qx - r;
        float dY = qy - r;
        sdf = max(dX, dY);
        // exp(0) == 1 for the larger axis, so only the smaller one needs exp():
        // identical weights, one transcendental fewer on most interior pixels.
        float e = exp(-abs(dX - dY) * 0.35);
        float2 w = dX >= dY ? float2(1.0, e) : float2(e, 1.0);
        d = float2(w.x, w.y * (py < 0.0 ? -1.0 : 1.0));
    }

    float2 pSign = float2(localPos.x < 0.0 ? -1.0 : 1.0, 1.0);
    float2 outwardNormal = float2(0.0, 0.0);
    float dLenSq = dot(d, d);
    if (dLenSq > 0.00001)
    {
        outwardNormal = d * rsqrt(dLenSq) * pSign;
    }

    return float3(-sdf, -outwardNormal.x, -outwardNormal.y);
}

#ifdef GLASS_PREFILTERED_BACKDROP
float3 captureLinear(float2 uv)
{
    float2 p = clamp(uv * detailRegion.xy, detailRegion.zw, detailRegion.xy - detailRegion.zw);
    return detailTexture.SampleLevel(linearSampler, p, 0).rgb;
}

float3 plateSrgb(float2 uv)
{
    float2 p = clamp(uv * sourceRegion.xy, sourceRegion.zw, sourceRegion.xy - sourceRegion.zw);
    return sourceTexture.SampleLevel(linearSampler, p, 0).rgb;
}

float3 finishPlate(float3 color, float2 pixel)
{
    float luma = luminance(color);
    float saturation = max(lens[20].x, 0.0);
    saturation = lerp(saturation, min(saturation, 1.0), smoothstep(0.7, 1.0, luma));
    color = luma + (color - luma) * saturation + lens[21].x;
    if (lens[14].x > 0.001)
        color += (rand(floor(pixel)) - 0.5) * (saturate(lens[14].x) * 0.24);
    return saturate(color);
}

float4 surfaceSlope(float depth)
{
    float edge = 1.0 - depth;
    float loss = lens[10].y * exp2(-depth * lens[12].y);
    float base = max(1.0 - loss, 0.0001);
    float power = max(lens[13].x, 0.1);
    float curve = pow(base, power);
    float derivative = loss < 0.9999 ? power * curve * loss * lens[12].z / base : 0.0;
    float bend = 1.0 - curve + edge * edge * lens[15].y;
    float slope = derivative + 2.0 * edge * lens[15].y;
    float envelope = edge * edge;
    float height = 0.68 + 0.28 * saturate(bend);
    float falloff = 2.0 * edge * height;
    if (bend > 0.0 && bend < 1.0)
        falloff += 0.28 * slope * envelope;
    float shoulder = envelope * height;
    float rollScale = lens[6].y / lens[31].y;
    float roll = saturate(1.0 - depth * rollScale);
    falloff = falloff * (1.0 - roll * roll) + (0.99 - shoulder) * 2.0 * roll * rollScale;
    float radialLoss = min(1.0 - curve, 0.5);
    float radialSlope = curve > 0.5 ? derivative : 0.0;
    float pull = lens[30].z * radialLoss * edge * edge;
    float pullSlope = lens[30].z * lens[6].z * edge * (radialSlope * edge + 2.0 * radialLoss);
    return float4(lerp(shoulder, 0.99, roll * roll), falloff, pull, pullSlope);
}

float3 transmissionLinear(float2 uv)
{
    float3 color = 0.0;
    [branch]
    if (lens[18].y <= 0.0)
        color = captureLinear(uv);
    else
        color = srgbToLinear(plateSrgb(uv));
    return color;
}

float3 sampleShell(float2 uv, float2 axisUv, float split, float footprint)
{
    float3 transmitted = transmissionLinear(uv);
    if (split > 0.001)
    {
        transmitted.r = transmissionLinear(uv - axisUv * split).r;
        transmitted.b = transmissionLinear(uv + axisUv * split).b;
    }
    if (footprint > 1.5)
    {
        float2 offset = axisUv * min((footprint - 1.0) * 0.25, 3.0);
        float3 left = transmissionLinear(uv - offset);
        float3 right = transmissionLinear(uv + offset);
        transmitted = 0.5 * transmitted + 0.25 * (left + right);
    }
    return transmitted;
}

float3 shadeShell(float2 baseUv, float2 invSize, float2 localPos, float2 normal, float depth)
{
    const float eta = 1.0 / 1.5;
    float4 slope = surfaceSlope(depth);
    float sinI = slope.x;
    float cosI = sqrt(saturate(1.0 - sinI * sinI));
    float cosT = sqrt(saturate(1.0 - eta * eta * sinI * sinI));
    float edge = 1.0 - depth;
    float2 along = float2(-normal.y, normal.x);
    float2 centerScale = float2(lens[2].z, lens[3].z);
    float2 toCenter = localPos * centerScale;
    normal = safeNormalize(normal + along * (0.85 * edge * dot(toCenter, along)));
    float3 surface = float3(-normal * sinI, cosI);
    float3 ray = refract(float3(0, 0, -1), surface, eta);
    float lever = lens[30].y;
    float tangent = dot(ray.xy, normal) / max(-ray.z, 0.0001);
    float path = lever * (1.0 + tangent * tangent);
    float stepSize = 1.0 - path * lens[6].z * slope.y * (1.0 / cosI - eta / cosT);
    stepSize += slope.z * dot(normal * normal, centerScale) - slope.w * dot(normal, toCenter);
    float split = min(3.0, 0.05 * max(lens[19].x, 0.0) * path * eta * eta * sinI / cosT);
    float2 axisUv = normal * invSize;
    float2 uv = baseUv + (normal * (lever * tangent) + toCenter * slope.z) * invSize;
    if (lens[17].x > 0.001)
    {
        float2 wave = sin(localPos.yx * 0.085 + localPos * 0.045);
        uv += wave * (lens[17].x * 5.0 * edge * edge) * invSize;
    }
    float3 transmitted = sampleShell(uv, axisUv, split, abs(stepSize));
    float3 reflection = reflect(float3(0, 0, -1), surface);
    float2 mirrorUv = baseUv + reflection.xy * (lens[6].y * (0.65 + depth)) * invSize;
    float3 reflected = captureLinear(1.0 - abs(1.0 - abs(mirrorUv)));
    float2 lightPos = float2(lens[28].y, lens[29].y);
    float2 lightScale = float2(lens[28].z, lens[29].z);
    float2 lightDelta = (lightPos - localPos) * lightScale;
    float3 light = normalize(float3(lightPos * lightScale, -0.4));
    float projection = dot(reflection.xy, light.xy);
    float key = saturate(reflection.z * light.z + projection);
    float opposite = saturate(reflection.z * light.z - projection);
    float proximity = 1.0 - 0.65 * smoother01(length(lightDelta));
    float specular = pow(key, 4.0) * (0.75 + 0.25 * proximity) + 0.75 * pow(opposite, 4.0);
    float touch = saturate(lens[24].x) * max(lens[26].x, 0.0) * (1.0 + saturate(lens[25].x));
    float fresnel = 0.04 + 0.96 * pow(1.0 - cosI, 5.0);
    float fromTop = localPos.y + 0.5 * lens[3].x;
    float inset = depth * lens[6].y;
    float sideFade = smoother01((fromTop - inset) / (2.0 * lens[31].y));
    float exposed = lerp(sideFade, 1.0, saturate(lens[7].x));
    float roll = smoother01(1.0 - inset / lens[31].y);
    float lip = exposed * roll;
    float rim = exposed * fresnel * edge * edge;
    float3 color = lerp(transmitted, reflected, saturate(rim * lens[16].z * 4.0));
    float glowBand = lip * smoothstep(0.0, 1.0, (lens[17].y - depth * lens[12].w) * lens[17].z);
    color *= 1.0 + lens[15].w * directionalGlow(float2(-toCenter.x, toCenter.y)) * glowBand;
    float irradiance = lens[15].x * (0.05 + 7.0 * roll * specular);
    irradiance += touch * 8.0 * roll * pow(key, 18.0) * proximity;
    float shine = rim * irradiance;
    color = (color + shine) / (1.0 + shine);
    float contrast = abs(luminance(transmitted - reflected));
    float focus = lip * contrast * saturate(1.0 - abs(stepSize)) * edge * edge;
    color += transmitted * focus * min(lens[16].y, 1.0) * (0.5 + 0.5 * dot(normal, light.xy));
    return linearToSrgb(color);
}

float4 refractPs(VertexOutput i) : SV_Target
{
    float2 invSize = float2(lens[0].y, lens[1].y);
    float2 halfSize = 0.5 * float2(lens[2].x, lens[3].x);
    float bleed = max(GLASS_BLEED, 0.0);
    float2 pixel = i.position.xy - bleed;
    float2 localPos = pixel - halfSize;
    if (any(abs(localPos) > halfSize + bleed + 1.5))
        return 0.0;

    float2 baseUv = (pixel + float2(lens[4].x, lens[5].x)) * invSize;
    float2 clearance = halfSize - abs(localPos);
    float pressed = saturate(lens[24].x) * saturate(lens[25].x);
    if (min(clearance.x, clearance.y) >= lens[26].w && pressed <= 0.001)
        return float4(finishPlate(plateSrgb(baseUv), pixel), 1.0);

    float3 field = notchDistanceField(localPos, halfSize, lens[7].x, lens[6].x, max(lens[8].x, 1.05));
    float alpha = saturate(field.x + 0.5);
    if (alpha <= 0.0)
    {
        if (bleed > 0.0)
            return float4(finishPlate(plateSrgb(baseUv), pixel), 1.0);
        return 0.0;
    }

    float2 uv = baseUv;
    float2 normal = field.yz;
    float illumination = 0.0;
    if (pressed > 0.001)
    {
        float2 delta = localPos - float2(lens[22].y, lens[23].y);
        float2 radial = delta * float2(lens[22].z, lens[23].z);
        float falloff = saturate(1.0 - dot(radial, radial));
        float contact = falloff * falloff;
        float2 flex = radial * (pressed * contact);
        uv -= flex * (lens[25].z * 3.0) * invSize;
        normal = safeNormalize(normal - flex * 0.45);
        illumination = contact * lens[25].w;
    }
    float depth = saturate(field.x * lens[6].z);
    float3 color;
    if (depth < 1.0)
        color = shadeShell(uv, invSize, localPos, normal, depth);
    else
        color = plateSrgb(uv);
    if (illumination > 0.0)
    {
        float3 transmitted = srgbToLinear(color);
        float3 response = (0.04 + transmitted) * saturate(1.0 - transmitted);
        color = linearToSrgb(transmitted + illumination * response);
    }
    color = finishPlate(color, pixel);
    if (bleed > 0.0)
    {
        if (alpha < 1.0)
            color = lerp(finishPlate(plateSrgb(baseUv), pixel), color, alpha);
        return float4(color, 1.0);
    }
    return float4(color * alpha, alpha);
}
#else
// Ultra-fast Bilinear Texture Sampling
float3 sampleSource(float2 sourcePixel, float2 rcpSourceSize)
{
    float2 uv = saturate(sourcePixel * rcpSourceSize);
    return tex2D(input, uv).rgb;
}

// Hardware-bilinear 9-tap Gaussian blur inside the single refraction pass.
// Eliminates a separate full-surface WPF BlurEffect render target pass.
float3 sampleBlurredSource(float2 sourcePixel, float2 rcpSourceSize, float radius)
{
    float3 center = sampleSource(sourcePixel, rcpSourceSize);
    if (radius < 0.5)
        return center;

    float2 d1 = float2(radius * 0.75, radius * 0.75);
    float2 d2 = float2(radius * 1.50, 0.0);

    float3 sum = center * 0.20;
    sum += sampleSource(sourcePixel + float2( d1.x,  d1.y), rcpSourceSize) * 0.12;
    sum += sampleSource(sourcePixel + float2(-d1.x,  d1.y), rcpSourceSize) * 0.12;
    sum += sampleSource(sourcePixel + float2( d1.x, -d1.y), rcpSourceSize) * 0.12;
    sum += sampleSource(sourcePixel + float2(-d1.x, -d1.y), rcpSourceSize) * 0.12;
    sum += sampleSource(sourcePixel + float2( d2.x,  0.0),  rcpSourceSize) * 0.08;
    sum += sampleSource(sourcePixel + float2(-d2.x,  0.0),  rcpSourceSize) * 0.08;
    sum += sampleSource(sourcePixel + float2( 0.0,   d2.x), rcpSourceSize) * 0.08;
    sum += sampleSource(sourcePixel + float2( 0.0,  -d2.x), rcpSourceSize) * 0.08;
    return sum;
}

// Integrate about the original ray. For a compressed pixel the two halves
// also measure the colour gradient along the direction of dispersion.
float3 sampleTransmission(float2 pixel, float2 axis, float spread, float chroma, float2 rcpSize, float blur)
{
    // WPF may already take nine taps per ray for its blur. Keep its PS 3.0
    // sampler budget at two rays, including when the bevel is compressed.
    bool filtered = spread > 0.125 && blur < 0.5;
    float outerOffset = filtered ? spread : 0.0;
    float innerOffset = filtered ? spread : chroma;
    float3 col = sampleBlurredSource(pixel - axis * outerOffset, rcpSize, blur);
    if (innerOffset > 0.01)
    {
        float3 inner = sampleBlurredSource(pixel + axis * innerOffset, rcpSize, blur);
        float3 weight = float3(-0.45, 0.0, 1.0);
        if (filtered) weight = 0.5 + 0.5 * weight * saturate(chroma / innerOffset);
        col += (inner - col) * weight;
    }
    return saturate(col);
}

// Plain backdrop for the animation bleed band, with the same tone adjustments
// as the glass body so the band reads as glass, not as a flat fill.
float3 bleedBackdrop(float2 basePixel, float2 rcpSourceSize)
{
    float3 c = sampleSource(basePixel, rcpSourceSize);
    float lum = luminance(c);
    c = float3(lum, lum, lum) + (c - float3(lum, lum, lum)) * max(satFactor, 0.0);
    return saturate(c + brightAdd);
}

float3 finishGlass(float3 col, float2 pixel)
{
    float grainStrength = saturate(u_noise);
    if (grainStrength > 0.001)
        col += (rand(floor(pixel)) - 0.5) * (grainStrength * 0.24);
    float lum = luminance(col);
    return saturate(lum + (col - lum) * max(satFactor, 0.0) + brightAdd);
}

float4 shadeGlass(float2 rasterPixel, float2 rcpSourceSize)
{
    float2 notchSize = float2(notchW, notchH);

    float bleed = 0.0;
    float npx = rasterPixel.x - bleed;
    float npy = rasterPixel.y - bleed;

    float2 localPos = float2(npx - notchW * 0.5, npy - notchH * 0.5);
    float2 halfSize = notchSize * 0.5;

    // Fast Bounding Box Pre-Cull:
    // Any pixel outside the notch boundary + 1.5px antialias padding has alpha = 0.
    // Early exit immediately bypasses all SDF, pow(), refraction, glow, and sampling logic!
    if (abs(localPos.x) > halfSize.x + 1.5 + bleed || abs(localPos.y) > halfSize.y + 1.5 + bleed)
    {
        return float4(0.0, 0.0, 0.0, 0.0);
    }

    float2 basePixel = float2(npx + offX, npy + offY);

    // OverShifted parameters
    float nSquircle = max(powerFactor, 1.05);
    float bevelAmt = saturate(bevelMode);
    float paramA = max(u_a, 0.0);
    float paramB = max(u_b, 0.0);
    float paramC = max(u_c, 0.1);
    float paramD = max(u_d, 0.1) * lerp(1.0, 0.58, bevelAmt);
    float fPow   = max(u_fPower, 0.1);
    float bend   = max(edgeBend, 0.0);

    // Compute SDF and normal
    float notchRadius = min(halfSize.x, halfSize.y);
    float rimRadius = min(notchRadius, 24.0);
    float invRim = 1.0 / max(rimRadius, 1.0);
    float logBase = log2(paramC * M_E);
    float edgeLoss = paramB * exp2(-paramA * logBase);
    float decay = paramD * logBase;
    float dome = lerp(0.16, 0.36, bevelAmt) * saturate(paramB * 0.45);
    float lever = rimRadius * 1.5 * bend;
    float invLightRim = 1.0 / max(bottomCornerR * 0.85, lerp(18.0, 28.0, bevelAmt));
    float specStrength = clamp(u_glowWeight, 0.0, 2.5);
    float reflectScale = clamp(u_glowBias, 0.0, 2.5) * 0.72 + specStrength * 0.42;
    float reflectPeak = sqrt(reflectScale);
    float glintScale = 0.14 + 0.35 * specStrength;
    float chamferWidth = lerp(1.8, 3.4, bevelAmt);
    float invChamferRange = 1.0 / (0.2 - chamferWidth);
    float3 field = notchDistanceField(localPos, halfSize, topCornerR, bottomCornerR, nSquircle);
    float insidePixels = field.x;
    float2 inwardNormal = field.yz;

    // Smooth anti-aliased silhouette alpha
    float alpha = saturate(insidePixels + 0.5);

    // Optical Rim & Normalized depth [0, 1] from edge to center
    float distNorm = saturate(insidePixels * invRim);
    float oneMinusDist = 1.0 - distNorm;

    // -----------------------------------------------------------------
    // Pointer interaction & dynamic ripple (only evaluated when pressed > 0.001)
    // -----------------------------------------------------------------
    float2 pointerDisplacement = 0.0;
    float interactionMask = 0.0;
    float interactionEnergy = 0.0;
    float active = saturate(pointerActive);
    float pressed = saturate(pressAmount) * active;

    if (pressed > 0.001)
    {
        float2 pointer01 = saturate(float2(pointerX, pointerY));
        float2 pointerLocal = pointer01 * notchSize - halfSize;
        float2 pointerDelta = localPos - pointerLocal;

        float radiusPixels = max(notchH * 0.70, 1.0);
        float2 interactionScale = float2(max(notchW * 0.35, radiusPixels * 2.0), max(notchH * 0.75, radiusPixels * 1.5));
        float interactionDist = length(pointerDelta / interactionScale);
        float ripplePhase = pressed * 4.71238898;
        float flex = max(flexStrength, 0.0) * lerp(0.5, 3.5, pressed);
        float energyGain = lerp(0.5, 1.0, pressed);
        interactionMask = smoothstep(1.0, 0.0, interactionDist) * active;
        interactionEnergy = interactionMask * energyGain;

        float2 radialFromPointer = safeNormalize(pointerDelta);

        // Dynamic wave / ripple flex
        float dimpleSlope = sin(saturate(interactionDist) * 6.2831853 - ripplePhase) * interactionMask;
        pointerDisplacement = radialFromPointer * (flex * dimpleSlope);

        // Dynamic flex on inward normal
        inwardNormal = safeNormalize(inwardNormal - radialFromPointer * (interactionMask * pressed * 0.06));
    }

    // -----------------------------------------------------------------
    // OverShifted Exponential Refraction Lens Formula + Deep Meniscus Dome
    // -----------------------------------------------------------------
    float grazing = oneMinusDist * oneMinusDist;
    // Scale lens-local coordinates towards the centre, as in the reference
    // shader. This also bends lines running across a flat side of the tray.
    float2 bendAxis = -localPos / halfSize;
    float2 displacement = 0.0;
    if (oneMinusDist > 0.0)
    {
        float loss = edgeLoss * exp2(-distNorm * distNorm * decay);
        float ray = 1.0 - loss - grazing * dome;
        float bounded = clamp(ray, 0.02, 1.25);
        float factor = bounded;
        if (abs(fPow - 1.0) >= 0.001)
            factor = pow(bounded, fPow);
        displacement = bendAxis * ((1.0 - factor) * lever * oneMinusDist);

        float distortAmt = clamp(u_glowEdge0, 0.0, 2.0);
        if (distortAmt > 0.001)
        {
            float2 wave = sin(localPos.yx * 0.085 + localPos.xy * 0.045);
            displacement += wave * (distortAmt * 5.0 * grazing);
        }
    }

    float2 sourcePixel = basePixel + displacement + pointerDisplacement;

    // -----------------------------------------------------------------
    // Keep green on the principal ray. The more strongly bent blue ray
    // also gives a local gradient for the smaller red shift.
    // -----------------------------------------------------------------
    float2 outwardNormal = -inwardNormal;
    float chromaAmount = min(max(u_chroma, 0.0) * 2.0, 3.0) * grazing;
    float activeBlur = clamp(blurRadius, 0.0, 28.0);
    // Measure the bent ray in actual WPF screen pixels before clipping the
    // silhouette, so all four lanes contribute a valid derivative at the lip.
    float2 footprint = float2(dot(ddx(sourcePixel), inwardNormal), dot(ddy(sourcePixel), inwardNormal));
    float footprintSq = dot(footprint, footprint);
    if (alpha <= 0.0) return 0.0;
    float spread = 0.25 * sqrt(max(footprintSq - 1.0, 0.0));
    float3 col = sampleTransmission(sourcePixel, bendAxis, spread, chromaAmount, rcpSourceSize, activeBlur);

    // -----------------------------------------------------------------
    // Screen-space reflection. Mirror the backdrop across the local tangent
    // and mix it with transmission as the surface turns away from the viewer.
    // -----------------------------------------------------------------
    float chamfer = smoothstep(0.0, 1.0, (insidePixels - chamferWidth) * invChamferRange);
    float reflectivity = grazing * reflectScale;
    if (reflectivity > 0.0)
    {
        // At the lip the curved surface scans two backdrop texels in the
        // normal direction per output pixel, while retaining tangential
        // detail. A nearby lamp therefore reads as a narrow arc.
        float mirrorTravel = insidePixels * (2.0 + oneMinusDist) + rimRadius * 0.65;
        float2 reflectedPixel = basePixel + outwardNormal * mirrorTravel;
        float3 reflected = sampleSource(reflectedPixel, rcpSourceSize);
        // Work per channel in display space. A warm light can brighten the
        // red return without coupling its dispersed ray into green.
        float3 contrast = saturate(reflected - col);
        // Concentrate the bright return on the rounded lip; its shoulder
        // still carries a softer image of the same source.
        float brightReturn = oneMinusDist * reflectPeak * (0.65 + 1.35 * chamfer);
        float3 weight = saturate(lerp(reflectivity, brightReturn, contrast));
        col = lerp(col, reflected, weight);
    }

    // -----------------------------------------------------------------
    // Apple Liquid Glass Micro-Bevel Chamfer Hairline (outer 1.8px..3.5px)
    // -----------------------------------------------------------------
    if (insidePixels < chamferWidth)
    {
        float facing = saturate(dot(outwardNormal, float2(-0.48, -0.88)) * 0.5 + 0.5);
        float glint = chamfer * facing * glintScale;
        col = lerp(col, float3(0.93, 0.96, 1.0), saturate(glint));
    }

    // -----------------------------------------------------------------
    // Touch Light & Dynamic Moving Highlight
    // -----------------------------------------------------------------
    float touchLightStrength = max(highlightStrength, 0.0);
    if (touchLightStrength > 0.001)
    {
        // Optical rim factor: confined strictly to the outer perimeter rim (18px)
        // This ensures the central notch body remains crystal clear with ZERO lighting seams
        float rim = 1.0 - smoother01(insidePixels * invLightRim);

        if (rim > 0.0001 || pressed > 0.001)
        {
            // Animated/spring-tracked light source local coordinate
            float2 lightLocal = float2(lightX, lightY) * notchSize - halfSize;
            float2 lightRay = lightLocal - localPos;
            float2 lightDistanceScale = max(notchSize * float2(0.72, 0.95), float2(1.0, 1.0));
            float2 scaledLightRay = lightRay / lightDistanceScale;
            float facing = max(dot(outwardNormal, lightRay), 0.0);
            float facingSq = saturate(facing * facing / max(dot(lightRay, lightRay), 0.000001));
            float lightFacing4 = facingSq * facingSq;

            float localLightFalloff = 1.0 - smoother01(length(scaledLightRay));

            // Specular highlight along the glass outer squircle rim (ambient when idle, focused when pressed)
            float specular = lightFacing4 * rim * touchLightStrength * lerp(0.45, 1.0, localLightFalloff) * lerp(0.55, 1.0, pressed);

            // Ambient touch light glow radiating from touch / cursor position during click / hold
            if (pressed > 0.001)
            {
                float touchGlow = interactionEnergy * (0.70 + 0.30 * rim) * touchLightStrength * 1.35;
                float3 ambientTouch = saturate(col * 0.70 + float3(0.55, 0.55, 0.55));
                col += touchGlow * (float3(0.08, 0.08, 0.10) + ambientTouch * 0.12);

                // Click / press reactive touch specular highlight
                float touchSpecular = interactionMask * pressed * 0.60 * touchLightStrength;
                float rimSpecular = lightFacing4 * rim * interactionMask * pressed * 0.80 * touchLightStrength;
                col += (touchSpecular + rimSpecular) * ambientTouch;
            }

            // Specular surface sheen spill along outer rim
            float3 ambientSpill = saturate(col * 1.08 + 0.04);
            col += specular * (float3(0.085, 0.088, 0.095) + ambientSpill * 0.075);
        }
    }

    col = finishGlass(col, localPos + halfSize);
    if (bleed > 0.0)
        return float4(lerp(bleedBackdrop(basePixel, rcpSourceSize), col, alpha), 1.0);
    return float4(col * alpha, alpha);
}

float4 main(float2 uv : TEXCOORD) : COLOR
{
    if (min(min(srcW, srcH), min(notchW, notchH)) < 1.0)
        return tex2D(input, saturate(uv));
    float2 sourceSize = float2(srcW, srcH);
    return shadeGlass(uv * sourceSize, 1.0 / sourceSize);
}
#endif
