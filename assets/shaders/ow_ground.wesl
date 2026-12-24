// Open World ground: five photo PBR layers (grass, meadow, soil/forest floor,
// rock, gravel) blended by land-cover weights stored in vertex colour with
// height-weighted transitions, rotated dual-scale anti-tiling, distance normal
// fade, safe tangent framing, glossy rain puddles and slope-aware snow cover.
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
    return vnoise(uv * 0.009) * 0.52 + vnoise(uv * 0.029 + 7.1) * 0.30 + vnoise(uv * 0.095 + 3.7) * 0.18;
}

// True 2D rotation (~37 deg) scaled down to break up any visible photo tile grid.
fn far_uv(uv: vec2<f32>) -> vec2<f32> {
    let r = vec2<f32>(uv.x * 0.7986 - uv.y * 0.6018, uv.x * 0.6018 + uv.y * 0.7986);
    return r * 0.243 + vec2<f32>(0.37, 0.19);
}

// Dual-scale anti-tiling sample: 2 fetches instead of 3 (faster and sharper).
fn layer_albedo(t: texture_2d<f32>, s: sampler, uv: vec2<f32>, bias: f32, blend: f32) -> vec3<f32> {
    let near = textureSampleBias(t, s, uv, bias).rgb;
    let far = textureSampleBias(t, s, far_uv(uv), bias).rgb;
    return mix(near, far, blend);
}

fn layer_normal(t: texture_2d<f32>, s: sampler, uv: vec2<f32>, bias: f32, strength: f32, blend: f32) -> vec3<f32> {
    let a = textureSampleBias(t, s, uv, bias).xyz * 2.0 - vec3<f32>(1.0);
    let b = textureSampleBias(t, s, far_uv(uv), bias).xyz * 2.0 - vec3<f32>(1.0);
    let xy = mix(a.xy, b.xy, blend * 0.55) * strength;
    let z = max(mix(a.z, b.z, blend * 0.55), 0.22);
    return normalize(vec3<f32>(xy, z));
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.299, 0.587, 0.114));
}

// Height-biased blend weight so coarser layers (rock, gravel) poke sharply
// through softer layers instead of mushing linearly.
fn sharpen_weight(base_w: f32, height: f32) -> f32 {
    if (base_w <= 0.002) {
        return 0.0;
    }
    return pow(base_w, 1.35) * (0.55 + height * 0.90);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );

    let world_pos = pbr_input.world_position.xyz;
    let world = world_pos.xz;
    let uv = world / max(params.tile_m, 0.5);
    let bias = view.mip_bias;
    let dist = length(world_pos - view.world_position);
    let far_blend = clamp(0.18 + 0.42 * smoothstep(25.0, 260.0, dist), 0.0, 0.68);
    // Attenuate micro-normal contrast in the distance to suppress aliasing shimmer.
    let normal_fade = mix(1.0, 0.35, smoothstep(60.0, 420.0, dist));
    let n_strength = params.normal_strength * 1.15 * normal_fade;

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

    // Organic macro breakup of straight land-cover boundaries.
    let m = macro_noise(world);
    let fine_m = vnoise(world * 0.08 + vec2<f32>(11.3, 4.7));
    w_grass *= 0.72 + m * 0.56;
    w_meadow *= 0.72 + (1.0 - m) * 0.56;
    w_soil *= 0.78 + vnoise(world * 0.05) * 0.44;
    w_rock *= 0.78 + vnoise(world * 0.07 + 2.0) * 0.44;
    let n_sum = max(w_grass + w_meadow + w_soil + w_rock + w_gravel, 0.0001);
    w_grass /= n_sum;
    w_meadow /= n_sum;
    w_soil /= n_sum;
    w_rock /= n_sum;
    w_gravel /= n_sum;

    let blend_sel = clamp(far_blend + (fine_m - 0.5) * 0.16, 0.08, 0.78);

    // Per-pixel ambient occlusion from macro noise so crevices and hollows
    // read as depth instead of flat ground.
    let ao = 1.0 - clamp((m - 0.30) * 1.6, 0.0, 0.42);

    var albedo = vec3<f32>(0.0);
    var nrm = vec3<f32>(0.0);
    var rough = 0.0;
    var total_hw = 0.0;

    if (w_grass > 0.002) {
        let g_uv = uv * 0.25;
        let col = layer_albedo(t_grass_a, s_grass_a, g_uv, bias, blend_sel) * vec3<f32>(0.42, 0.70, 0.24);
        let hw = sharpen_weight(w_grass, luma(col) * 1.15);
        albedo += col * hw;
        nrm += layer_normal(t_grass_n, s_grass_n, g_uv, bias, n_strength, blend_sel) * hw;
        rough += 0.87 * hw;
        total_hw += hw;
    }
    if (w_meadow > 0.002) {
        let m_uv = uv * 0.22 + vec2<f32>(0.13, 0.71);
        let col = layer_albedo(t_meadow_a, s_meadow_a, m_uv, bias, blend_sel) * vec3<f32>(0.58, 0.72, 0.27);
        let hw = sharpen_weight(w_meadow, luma(col) * 1.12);
        albedo += col * hw;
        nrm += layer_normal(t_meadow_n, s_meadow_n, m_uv, bias, n_strength, blend_sel) * hw;
        rough += 0.89 * hw;
        total_hw += hw;
    }
    if (w_soil > 0.002) {
        let s_uv = uv * 0.33 + vec2<f32>(0.53, 0.27);
        let col = layer_albedo(t_soil_a, s_soil_a, s_uv, bias, blend_sel) * vec3<f32>(0.62, 0.48, 0.36);
        let hw = sharpen_weight(w_soil, luma(col) * 0.95);
        albedo += col * hw;
        nrm += layer_normal(t_soil_n, s_soil_n, s_uv, bias, n_strength, blend_sel) * hw;
        rough += 0.93 * hw;
        total_hw += hw;
    }
    if (w_rock > 0.002) {
        let r_uv = uv * 0.20 + vec2<f32>(0.31, 0.83);
        let col = layer_albedo(t_rock_a, s_rock_a, r_uv, bias, blend_sel) * vec3<f32>(0.68, 0.68, 0.66);
        let hw = sharpen_weight(w_rock, luma(col) * 1.35 + 0.12);
        albedo += col * hw;
        nrm += layer_normal(t_rock_n, s_rock_n, r_uv, bias, n_strength * 1.15, blend_sel) * hw;
        rough += 0.72 * hw;
        total_hw += hw;
    }
    if (w_gravel > 0.002) {
        let v_uv = uv * 0.42 + vec2<f32>(0.77, 0.11);
        let col = layer_albedo(t_gravel_a, s_gravel_a, v_uv, bias, blend_sel) * vec3<f32>(0.76, 0.73, 0.67);
        let hw = sharpen_weight(w_gravel, luma(col) * 1.25 + 0.06);
        albedo += col * hw;
        nrm += layer_normal(t_gravel_n, s_gravel_n, v_uv, bias, n_strength * 1.1, blend_sel) * hw;
        rough += 0.80 * hw;
        total_hw += hw;
    }

    let inv_hw = 1.0 / max(total_hw, 0.0001);
    albedo *= inv_hw;
    nrm *= inv_hw;
    rough *= inv_hw;

    // Large-scale colour variation: sunlit dry patches and cooler damp hollows.
    let tint = 0.84 + m * 0.30;
    let warm_shift = mix(vec3<f32>(0.94, 1.02, 0.96), vec3<f32>(1.06, 1.01, 0.88), fine_m);
    albedo *= tint * warm_shift * ao;

    let n_world = normalize(pbr_input.world_normal);
    let flat_slope = clamp(n_world.y, 0.0, 1.0);

    // Settled snow: patchy at first, sticks better on flatter ground than rock cliffs.
    let snow = clamp(ow_weather.x, 0.0, 1.0);
    var sn = 0.0;
    if (snow > 0.002) {
        let patchy = (m - 0.5) * 0.55 + vnoise(world * 0.045 + 9.3) * 0.35 - 0.10;
        let slope_keep = smoothstep(0.45, 0.82, flat_slope);
        sn = clamp((snow * 1.38 + patchy) * slope_keep, 0.0, 1.0);
        let snow_col = vec3<f32>(0.88, 0.92, 0.98) * (0.86 + m * 0.22);
        albedo = mix(albedo, snow_col, sn);
        rough = mix(rough, 0.88, sn);
    }

    // Rain wetness darkens the ground and creates glossy damp patches/puddles.
    let wet = clamp(ow_weather.y, 0.0, 1.0) * (1.0 - sn);
    var puddle = 0.0;
    if (wet > 0.002) {
        let damp_patch = smoothstep(0.42, 0.72, vnoise(world * 0.08 + vec2<f32>(2.1, 6.7)));
        puddle = wet * damp_patch * smoothstep(0.88, 0.98, flat_slope);
        albedo *= mix(1.0, 0.58, wet * (0.65 + 0.35 * damp_patch));
        rough = mix(rough, 0.42, wet * 0.65);
        rough = mix(rough, 0.14, puddle * 0.85);
    }

    pbr_input.material.base_color = vec4<f32>(albedo, 1.0);
    pbr_input.material.perceptual_roughness = clamp(rough * params.rough_scale, 0.12, 1.0);
    pbr_input.material.reflectance = vec3<f32>(mix(0.32, 0.62, wet * 0.7 + puddle * 0.3));

    // Safe tangent frame (avoids zero cross product on north/south faces).
    let ref_axis = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n_world.z) > 0.9);
    let t1 = normalize(cross(n_world, ref_axis));
    let t2 = cross(n_world, t1);
    let n_tan = normalize(nrm + vec3<f32>(0.0, 0.0, 0.0001));
    let perturbed = normalize(t1 * n_tan.x + t2 * n_tan.y + n_world * max(n_tan.z, 0.2));
    // Puddles flatten out the micro-normal so they catch clean reflections.
    let n_mix = 0.88 * (1.0 - puddle * 0.85) * (1.0 - sn * 0.55);
    pbr_input.N = normalize(mix(n_world, perturbed, n_mix));

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
