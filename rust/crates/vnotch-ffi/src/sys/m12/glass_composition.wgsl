@group(0) @binding(0) var<uniform> layout_data: array<vec4f, 10>;
@group(0) @binding(1) var plate: texture_2d<f32>;
@group(0) @binding(2) var controls: texture_2d<f32>;
@group(0) @binding(3) var linear_sampler: sampler;
@group(0) @binding(4) var backdrop: texture_2d<f32>;

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) dispersion: f32,
}

fn white_at(texel: vec2f) -> bool {
    let size = vec2f(textureDimensions(backdrop));
    if any(texel < vec2f(0.0)) || any(texel >= size) { return false; }
    return all(textureLoad(backdrop, vec2i(texel), 0).rgb == vec3f(1.0));
}

fn menu_dispersion() -> f32 {
    let strength = layout_data[9].w;
    if strength <= 0.0 { return 0.0; }
    let shape = layout_data[0];
    let mapping = layout_data[2];
    let center = layout_data[7].xy + (shape.xy - layout_data[4].xy - mapping.xy) * mapping.zw;
    let step = shape.zw * mapping.zw * 0.45;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            if !white_at(center + vec2f(vec2i(x, y)) * step) { return 0.0; }
        }
    }
    return strength;
}

@vertex
fn vertex(@builtin(vertex_index) id: u32) -> VertexOutput {
    let p = array(vec2f(-1,-1), vec2f(3,-1), vec2f(-1,3));
    return VertexOutput(vec4f(p[id],0,1), menu_dispersion());
}

fn corner_distance(delta: vec2f, radius: f32, exponent: f32) -> f32 {
    let edge = max(delta.x, delta.y);
    if edge <= 0.0 { return edge - radius; }
    let q = max(delta, vec2f(1e-7));
    if exponent == 2.0 { return length(q) - radius; }
    let norm = pow(pow(q.x, exponent) + pow(q.y, exponent), 1.0 / exponent);
    let gradient = pow(q / norm, vec2f(exponent - 1.0));
    return (norm - radius) / length(gradient);
}

@fragment
fn compose(input: VertexOutput) -> @location(0) vec4f {
    let pos = input.position;
    let bounds = layout_data[6];
    let pixel = vec2f(select(pos.x, bounds.x - pos.x, bounds.y > 0), pos.y);
    let ui = textureLoad(controls, vec2i(pixel), 0) * layout_data[9].y;
    if pixel.x < bounds.z || pixel.x >= bounds.w { return ui; }
    let shape = layout_data[0];
    let radii = layout_data[1];
    let mapping = layout_data[2];
    let opacity = layout_data[3];
    let shell = layout_data[5];
    let crop = layout_data[7];
    let p = pixel - shape.xy;
    let r = select(radii.x, radii.y, p.y > 0);
    let d = abs(p) - shape.zw + r;
    let panel = corner_distance(d, r, select(radii.z, shell.w, p.y > 0));
    var distance = panel;
    let button = layout_data[8];
    let spacing = layout_data[9].x;
    if spacing > 0.0 && panel < spacing && all(button.zw > vec2f(0.0)) {
        let half_size = button.zw * 0.5;
        let radius = min(half_size.x, half_size.y);
        let delta = abs(pixel - button.xy - half_size) - half_size + radius;
        let trigger = corner_distance(delta, radius, 2.0);
        let overlap = max(spacing - abs(trigger - distance), 0.0);
        if trigger < spacing && (overlap > 0.0 || panel <= 0.0) {
            distance = max(min(panel, trigger) - overlap * overlap / (4.0 * spacing), -trigger);
        }
    }
    let coverage = saturate(0.5 - distance);
    let local = (pos.xy - layout_data[4].xy - mapping.xy) * mapping.zw;
    let texel = crop.xy + local;
    let dimensions = vec2f(textureDimensions(plate));
    let uv = texel / dimensions;
    var rgb = textureSampleLevel(plate, linear_sampler, uv, 0).rgb;
    let available = all(texel >= vec2f(0.5)) && all(texel <= dimensions - 0.5);
    let menu = layout_data[9].w >= 0.0;
    var shadow = 0.0;
    if shell.y > 0.0 && coverage < 1.0 && distance <= panel {
        var shadow_distance = panel;
        if layout_data[9].z != 0.0 {
            let shifted = p - vec2f(0.0, layout_data[9].z);
            let radius = select(radii.x, radii.y, shifted.y > 0.0);
            let power = select(radii.z, shell.w, shifted.y > 0.0);
            shadow_distance = corner_distance(abs(shifted) - shape.zw + radius, radius, power);
        }
        let x = shadow_distance * 0.15 * shell.z / radii.w;
        if menu {
            shadow = shell.y / (1.0 + exp(x * (1.5976 + 0.07056 * x * x)));
        } else {
            shadow = shell.y * 0.5 * exp(-max(0.0, x));
        }
    }
    var background: vec4f;
    if menu {
        let rim = 2.0 * radii.w;
        if input.dispersion > 0.0 && panel <= 0.5 && panel > -rim && available && white_at(texel) {
            let normal = sign(p) * max(d, vec2f(0.0));
            let strength = input.dispersion * (1.0 - smoothstep(0.0, rim, -panel));
            let shift = normal / max(length(normal), 1e-6) * (strength * rim);
            if white_at(texel + shift) && white_at(texel - shift) {
                rgb.r = textureSampleLevel(plate, linear_sampler, uv + shift / dimensions, 0).r;
                rgb.b = textureSampleLevel(plate, linear_sampler, uv - shift / dimensions, 0).b;
            }
        }
        let glass = vec4f(rgb, 1.0) * select(0.0, opacity.x, available);
        let peak = max(max(glass.r, glass.g), glass.b) + (1.0 - glass.a);
        let headroom = max(1.0 - opacity.z, 1.0 / 255.0);
        let excess = max(peak - headroom * 0.5, 0.0);
        let shade = saturate(-distance / radii.w) * excess / (headroom + excess);
        let protected_glass = mix(glass, vec4f(0,0,0,1), shade);
        background = mix(vec4f(0,0,0,shadow), protected_glass, coverage);
    } else {
        let luma = dot(rgb, vec3f(0.2126, 0.7152, 0.0722));
        let brightness = saturate((luma * 255.0 - 64.0) / 191.0);
        let shade = select(0.0, max(opacity.y, 0.35 * opacity.z) * brightness * ui.a, shell.x > 0);
        let glass = vec4f(rgb * (1.0-shade),1) * opacity.x;
        let rim = max(1.0, 0.5 * radii.w) + 0.5;
        let optical = select(0.0, saturate(rim + 1.0 - distance), available);
        background = mix(vec4f(0,0,0,shadow * (1.0 - coverage)),glass,optical);
    }
    let foreground = ui * select(min(coverage, saturate(0.5 - panel)), 1.0, shell.x > 0);
    return (foreground + background * (1.0-foreground.a)) * opacity.w;
}
