// Open World water and glass. Rotated multi-octave ripple normals perturb the
// surface without repeating linearly. Schlick Fresnel mixes deep teal water
// absorption with a reflection: the ray-traced reflection/refraction atlas
// when the compute pass is on (look.y == 1), otherwise an analytic sky
// reflection with a tight GGX-like sun glint. Sun/sky lighting, shadows and
// fog come from the Bevy PBR pipeline.
import bevy_pbr::render::{
    forward_io::{FragmentOutput, VertexOutput},
    mesh_view_bindings::{globals, view},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
};

struct WaterParams {
    params: vec4<f32>,
    look: vec4<f32>,
    rt: vec4<f32>,
    tint: vec4<f32>,
    sky_horizon: vec4<f32>,
    sky_zenith: vec4<f32>,
    sun_dir: vec4<f32>,
    sun_colour: vec4<f32>,
}

@group(3) @binding(100) var<uniform> w: WaterParams;
@group(3) @binding(101) var normal_map: texture_2d<f32>;
@group(3) @binding(102) var normal_sampler: sampler;
@group(3) @binding(103) var reflection_map: texture_2d<f32>;
@group(3) @binding(104) var reflection_sampler: sampler;
@group(3) @binding(105) var refraction_map: texture_2d<f32>;
@group(3) @binding(106) var refraction_sampler: sampler;

fn rot2(p: vec2<f32>, c: f32, s: f32) -> vec2<f32> {
    return vec2<f32>(p.x * c - p.y * s, p.x * s + p.y * c);
}

fn sky_radiance(dir: vec3<f32>) -> vec3<f32> {
    let up = clamp(dir.y, 0.0, 1.0);
    let grad = pow(up, 0.48);
    var col = mix(w.sky_horizon.rgb, w.sky_zenith.rgb, grad);
    let sun_d = normalize(w.sun_dir.xyz);
    let sun = max(dot(normalize(dir), sun_d), 0.0);
    col += w.sun_colour.rgb * (pow(sun, 420.0) * 32.0 + pow(sun, 28.0) * 0.42) * w.look.z;
    // Horizon haze under the sky line.
    let below = clamp(-dir.y * 6.0, 0.0, 1.0);
    col = mix(col, w.sky_horizon.rgb * 0.78, below);
    return col;
}

fn ripple_normal(uv: vec2<f32>, t: f32, strength: f32) -> vec3<f32> {
    // Rotate each wave octave so swells and capillaries never tile along a grid.
    let uv_a = uv + vec2<f32>(t * 0.029, t * 0.015);
    let uv_b = rot2(uv * 1.79, 0.78, 0.62) - vec2<f32>(t * 0.021, -t * 0.027);
    let uv_c = rot2(uv * 0.37, -0.52, 0.85) + vec2<f32>(t * 0.011, -t * 0.008);
    let a = textureSampleBias(normal_map, normal_sampler, uv_a, view.mip_bias).xyz * 2.0 - vec3<f32>(1.0);
    let b = textureSampleBias(normal_map, normal_sampler, uv_b, view.mip_bias).xyz * 2.0 - vec3<f32>(1.0);
    let c = textureSampleBias(normal_map, normal_sampler, uv_c, view.mip_bias).xyz * 2.0 - vec3<f32>(1.0);
    return normalize(vec3<f32>((a.xy * 0.85 + b.xy * 0.55 + c.xy * 0.95) * strength, 1.0));
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );

    let t = globals.time * w.params.y;
    let world_pos = pbr_input.world_position.xyz;
    let dist = length(world_pos - view.world_position);
    // Gentle distance fade on fine ripples suppresses shimmering on distant lakes.
    let rip_strength = w.params.z * mix(1.0, 0.42, smoothstep(80.0, 480.0, dist));
    let rip = ripple_normal(world_pos.xz * w.params.x, t, rip_strength);

    let n_world = normalize(pbr_input.world_normal);
    let ref_axis = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n_world.z) > 0.9);
    let t1 = normalize(cross(n_world, ref_axis));
    let t2 = cross(n_world, t1);
    let n_pert = normalize(t1 * rip.x + t2 * rip.y + n_world * max(rip.z, 0.25));
    pbr_input.N = normalize(mix(n_world, n_pert, 0.86));

    let V = normalize(pbr_input.V);
    let NdotV = max(dot(pbr_input.N, V), 0.001);
    let f0 = w.params.w;
    let fresnel = clamp(f0 + (1.0 - f0) * pow(1.0 - NdotV, 5.0), 0.0, 0.98);
    let R = reflect(-V, pbr_input.N);

    // Reflection and refraction radiance. Use the RT atlases when traced,
    // otherwise the crisp analytic sky reflection fallback.
    var reflection = sky_radiance(R);
    var traced_refr = vec3<f32>(0.0);
    var has_trace = false;
    if (w.look.y > 0.5 && w.rt.z > 0.5) {
        let vp = max(view.viewport.zw, vec2<f32>(1.0));
        let screen = clamp(in.position.xy / vp, vec2<f32>(0.0), vec2<f32>(1.0));
        let cols = w.rt.x;
        let rows = w.rt.y;
        let tiles = w.rt.z;
        let tx = min(floor(screen.x * cols), cols - 1.0);
        let ty = min(floor(screen.y * rows), rows - 1.0);
        let tile = min(tx + ty * cols, tiles - 1.0);
        let origin = vec2<f32>(tile % cols, floor(tile / cols)) / vec2<f32>(cols, rows);
        let local = fract(vec2<f32>(screen.x * cols, screen.y * rows));
        let distort = (rip.xy * 0.14) * vec2<f32>(1.0, 0.72);
        let rt_uv = origin + clamp(local + distort, vec2<f32>(0.004), vec2<f32>(0.996)) / vec2<f32>(cols, rows);
        let rt = textureSampleLevel(reflection_map, reflection_sampler, rt_uv, 0.0);
        if (rt.a > 0.5) {
            has_trace = true;
            reflection = rt.rgb;
            let r2 = textureSampleLevel(refraction_map, refraction_sampler, rt_uv, 0.0);
            let depth = r2.a * 32.0;
            // Water absorbs red first; glass (tint.w = 0) passes light cleanly.
            let k = exp(-depth * vec3<f32>(0.34, 0.12, 0.09) * w.tint.w);
            traced_refr = r2.rgb * k + w.tint.rgb * (1.0 - k) * w.tint.w;
        }
    }

    // Rich deep-to-shallow water body tint (no milky flat washout).
    let clarity = clamp(w.look.x, 0.0, 1.0);
    let deep = w.tint.rgb * (0.36 + 0.42 * (1.0 - clarity));
    let shallow = w.tint.rgb * vec3<f32>(0.95, 1.25, 1.22);
    var body = mix(deep, shallow, clarity * 0.35 + (1.0 - NdotV) * 0.12);
    if (has_trace) {
        body = traced_refr;
    }

    // Mix body and reflection strictly by physical Fresnel plus subtle wave slope glint.
    let wave_tilt = clamp(length(rip.xy) * 0.32, 0.0, 0.35);
    var surface = mix(body, reflection, clamp(fresnel + wave_tilt * 0.35, 0.0, 0.96));

    // Crisp sun sparkle across rippled micro-facets.
    let sun_d = normalize(w.sun_dir.xyz);
    let H = normalize(sun_d + V);
    let NdotH = max(dot(pbr_input.N, H), 0.0);
    let sparkle = pow(NdotH, 420.0) * 18.0 + pow(NdotH, 48.0) * 0.55;
    surface += w.sun_colour.rgb * sparkle * w.look.z * clamp(rip_strength, 0.0, 1.0) * max(sun_d.y, 0.0);

    pbr_input.material.base_color = vec4<f32>(surface, 1.0);
    pbr_input.material.perceptual_roughness = clamp(w.look.w, 0.02, 1.0);
    pbr_input.material.metallic = 0.0;
    pbr_input.material.reflectance = vec3<f32>(0.65);

    var out: FragmentOutput;
    let lit = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, lit);
    return out;
}
