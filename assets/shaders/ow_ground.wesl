// Open World ground: five photo PBR layers (grass, meadow, soil/forest floor,
// rock, gravel) blended by the land-cover weights stored in vertex colour.
// Each layer is sampled at two scales and blended with low-frequency noise so
// the repeat does not show from the cab. Normals are blended in the same
// weights. Lighting, shadows and fog stay with the Bevy PBR pipeline.
import bevy_pbr::render::{
    forward_io::{FragmentOutput, VertexOutput},
    mesh_view_bindings::view,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
};

struct GroundParams {
    tile_m: f32,
    normal_strength: f32,
    macro_amt: f32,
    rough_scale: f32,
}

@group(3) @binding(100) var<uniform> params: GroundParams;

@group(3) @binding(101) var t_grass_a: texture_2d<f32>;
@group(3) @binding(102) var s_grass_a: sampler;
@group(3) @binding(103) var t_grass_n: texture_2d<f32>;
@group(3) @binding(104) var s_grass_n: sampler;

@group(3) @binding(105) var t_meadow_a: texture_2d<f32>;
@group(3) @binding(106) var s_meadow_a: sampler;
@group(3) @binding(107) var t_meadow_n: texture_2d<f32>;
@group(3) @binding(108) var s_meadow_n: sampler;

@group(3) @binding(109) var t_soil_a: texture_2d<f32>;
@group(3) @binding(110) var s_soil_a: sampler;
@group(3) @binding(111) var t_soil_n: texture_2d<f32>;
@group(3) @binding(112) var s_soil_n: sampler;

@group(3) @binding(113) var t_rock_a: texture_2d<f32>;
@group(3) @binding(114) var s_rock_a: sampler;
@group(3) @binding(115) var t_rock_n: texture_2d<f32>;
@group(3) @binding(116) var s_rock_n: sampler;

@group(3) @binding(117) var t_gravel_a: texture_2d<f32>;
@group(3) @binding(118) var s_gravel_a: sampler;
@group(3) @binding(119) var t_gravel_n: texture_2d<f32>;
@group(3) @binding(120) var s_gravel_n: sampler;

// Live weather: x = settled snow cover, y = rain wetness, z = fog, w = falling snow.
@group(3) @binding(121) var<uniform> ow_weather: vec4<f32>;

fn hash21(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn macro_noise(uv: vec2<f32>) -> f32 {
    return vnoise(uv * 0.011) * 0.55 + vnoise(uv * 0.031 + 7.1) * 0.30 + vnoise(uv * 0.11 + 3.7) * 0.15;
}

fn layer_albedo(t: texture_2d<f32>, s: sampler, uv: vec2<f32>, bias: f32) -> vec3<f32> {
    // Blur the photo tile a little more than the pixel footprint asks for so
    // grazing slopes stay smooth at a distance.
    let b = bias + 0.75;
    let near = textureSampleBias(t, s, uv, b).rgb;
    let far = textureSampleBias(t, s, uv * 0.237 + vec2<f32>(0.37, 0.19), b).rgb;
    // Rotate the far sample so the repeat grid never lines up.
    let rot = textureSampleBias(t, s, uv * 0.271 + vec2<f32>(0.61, 0.43), b).rgb;
    return near * 0.62 + far * 0.22 + rot * 0.16;
}

fn layer_normal(t: texture_2d<f32>, s: sampler, uv: vec2<f32>, bias: f32, strength: f32) -> vec3<f32> {
    let a = textureSampleBias(t, s, uv, bias).xyz * 2.0 - vec3<f32>(1.0);
    let b = textureSampleBias(t, s, uv * 0.237 + vec2<f32>(0.37, 0.19), bias).xyz * 2.0 - vec3<f32>(1.0);
    var n = normalize(vec3<f32>((a.xy + b.xy * 0.6) * strength, max(a.z, 0.25)));
    return normalize(vec3<f32>(n.xy, n.z));
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );

    let world = pbr_input.world_position.xz;
    let uv = world / max(params.tile_m, 0.5);
    let bias = view.mip_bias;

    // Land-cover weights from vertex colour, with gravel as the remainder.
    let c = clamp(in.color, vec4<f32>(0.0), vec4<f32>(1.0));
    var w_grass = c.r;
    var w_meadow = c.g;
    var w_soil = c.b;
    var w_rock = c.a;
    var w_gravel = clamp(1.0 - (w_grass + w_meadow + w_soil + w_rock), 0.0, 1.0);
    let w_sum = max(w_grass + w_meadow + w_soil + w_rock + w_gravel, 0.0001);
    w_grass /= w_sum;
    w_meadow /= w_sum;
    w_soil /= w_sum;
    w_rock /= w_sum;
    w_gravel /= w_sum;

    // Break up the straight polygon edges of the land cover with noise.
    let m = macro_noise(world);
    w_grass *= 0.75 + m * 0.5;
    w_meadow *= 0.75 + (1.0 - m) * 0.5;
    w_soil *= 0.8 + vnoise(world * 0.05) * 0.4;
    w_rock *= 0.8 + vnoise(world * 0.07 + 2.0) * 0.4;
    let n_sum = max(w_grass + w_meadow + w_soil + w_rock + w_gravel, 0.0001);
    w_grass /= n_sum;
    w_meadow /= n_sum;
    w_soil /= n_sum;
    w_rock /= n_sum;
    w_gravel /= n_sum;

    var albedo = vec3<f32>(0.0);
    var nrm = vec3<f32>(0.0);
    var rough = 0.0;
    // Per-layer colour grade: the photo tiles are pale on their own; grass
    // and meadow are pushed toward real greens, soil toward brown earth.
    if (w_grass > 0.002) {
        albedo += layer_albedo(t_grass_a, s_grass_a, uv * 0.25, bias) * vec3<f32>(0.46, 0.74, 0.28) * w_grass;
        nrm += layer_normal(t_grass_n, s_grass_n, uv * 0.25, bias, params.normal_strength) * w_grass;
        rough += 0.86 * w_grass;
    }
    if (w_meadow > 0.002) {
        albedo += layer_albedo(t_meadow_a, s_meadow_a, uv * 0.22 + vec2<f32>(0.13, 0.71), bias) * vec3<f32>(0.62, 0.76, 0.30) * w_meadow;
        nrm += layer_normal(t_meadow_n, s_meadow_n, uv * 0.22 + vec2<f32>(0.13, 0.71), bias, params.normal_strength) * w_meadow;
        rough += 0.88 * w_meadow;
    }
    if (w_soil > 0.002) {
        albedo += layer_albedo(t_soil_a, s_soil_a, uv * 0.33 + vec2<f32>(0.53, 0.27), bias) * vec3<f32>(0.66, 0.52, 0.40) * w_soil;
        nrm += layer_normal(t_soil_n, s_soil_n, uv * 0.33 + vec2<f32>(0.53, 0.27), bias, params.normal_strength) * w_soil;
        rough += 0.92 * w_soil;
    }
    if (w_rock > 0.002) {
        albedo += layer_albedo(t_rock_a, s_rock_a, uv * 0.20 + vec2<f32>(0.31, 0.83), bias) * vec3<f32>(0.72, 0.72, 0.70) * w_rock;
        nrm += layer_normal(t_rock_n, s_rock_n, uv * 0.20 + vec2<f32>(0.31, 0.83), bias, params.normal_strength) * w_rock;
        rough += 0.74 * w_rock;
    }
    if (w_gravel > 0.002) {
        albedo += layer_albedo(t_gravel_a, s_gravel_a, uv * 0.42 + vec2<f32>(0.77, 0.11), bias) * vec3<f32>(0.80, 0.78, 0.72) * w_gravel;
        nrm += layer_normal(t_gravel_n, s_gravel_n, uv * 0.42 + vec2<f32>(0.77, 0.11), bias, params.normal_strength) * w_gravel;
        rough += 0.82 * w_gravel;
    }

    // Large-scale colour variation: fields and verges are never one flat tone.
    let tint = 0.88 + m * 0.24;
    albedo *= vec3<f32>(tint * 1.0, tint * 1.02, tint * 0.92);

    // Settled snow: patchy at first, full cover when snow_cover is high.
    let snow = clamp(ow_weather.x, 0.0, 1.0);
    if (snow > 0.002) {
        let patchy = (m - 0.5) * 0.55 + vnoise(world * 0.045 + 9.3) * 0.35 - 0.12;
        let sn = clamp(snow * 1.35 + patchy, 0.0, 1.0);
        let snow_col = vec3<f32>(0.88, 0.91, 0.96) * (0.86 + m * 0.22);
        albedo = mix(albedo, snow_col, sn);
        rough = mix(rough, 0.92, sn);
    }
    // Rain wetness darkens the ground and makes it glossier.
    let wet = clamp(ow_weather.y, 0.0, 1.0) * (1.0 - snow);
    if (wet > 0.002) {
        albedo *= mix(1.0, 0.66, wet);
        rough = mix(rough, 0.78, wet * 0.45);
    }

    pbr_input.material.base_color = vec4<f32>(albedo, 1.0);
    pbr_input.material.perceptual_roughness = clamp(rough * params.rough_scale, 0.35, 1.0);

    // Perturb the shading normal with the blended tangent-space normal.
    let n_world = normalize(pbr_input.world_normal);
    let t1 = normalize(cross(n_world, vec3<f32>(0.0, 0.0, 1.0)));
    let t2 = cross(n_world, t1);
    let n_tan = normalize(nrm + vec3<f32>(0.0, 0.0, 0.0001));
    let perturbed = normalize(t1 * n_tan.x + t2 * n_tan.y + n_world * max(n_tan.z, 0.2));
    pbr_input.N = normalize(mix(n_world, perturbed, 0.55));

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
