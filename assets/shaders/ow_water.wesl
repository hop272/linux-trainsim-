// Open World water and glass. Two scrolling ripple normals perturb the
// surface. Fresnel mixes the deep colour with a reflection: the ray-traced
// reflection/refraction atlas when the compute pass is on (look.y == 1),
// otherwise an analytic sky reflection with a sun glint. Sun/sky lighting,
// shadows and fog come from the Bevy PBR pipeline.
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

fn sky_radiance(dir: vec3<f32>) -> vec3<f32> {
    let up = clamp(dir.y, 0.0, 1.0);
    let grad = pow(up, 0.45);
    var col = mix(w.sky_horizon.rgb, w.sky_zenith.rgb, grad);
    let sun = max(dot(normalize(dir), normalize(w.sun_dir.xyz)), 0.0);
    col += w.sun_colour.rgb * (pow(sun, 380.0) * 40.0 + pow(sun, 24.0) * 0.45) * w.look.z;
    // Horizon haze under the sky line.
    let below = clamp(-dir.y * 6.0, 0.0, 1.0);
    col = mix(col, w.sky_horizon.rgb * 0.82, below);
    return col;
}

fn ripple_normal(uv: vec2<f32>, t: f32, strength: f32) -> vec3<f32> {
    let a = textureSampleBias(normal_map, normal_sampler, uv + vec2<f32>(t * 0.031, t * 0.017), view.mip_bias).xyz * 2.0 - vec3<f32>(1.0);
    let b = textureSampleBias(normal_map, normal_sampler, uv * 1.73 - vec2<f32>(t * 0.023, -t * 0.029), view.mip_bias).xyz * 2.0 - vec3<f32>(1.0);
    let c = textureSampleBias(normal_map, normal_sampler, uv * 0.41 + vec2<f32>(t * 0.011, -t * 0.009), view.mip_bias).xyz * 2.0 - vec3<f32>(1.0);
    let n = normalize(vec3<f32>((a.xy + b.xy * 0.65 + c.xy * 0.9) * strength, 1.0));
    return n;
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
    let world = pbr_input.world_position.xz;
    let uv = world * w.params.x;
    let rip = ripple_normal(uv, t, w.params.z);

    let n_world = normalize(pbr_input.world_normal);
    let t1 = normalize(cross(n_world, vec3<f32>(0.0, 0.0, 1.0)) + vec3<f32>(0.001));
    let t2 = cross(n_world, t1);
    let n_pert = normalize(t1 * rip.x + t2 * rip.y + n_world * max(rip.z, 0.25));
    pbr_input.N = normalize(mix(n_world, n_pert, 0.85));

    let V = normalize(pbr_input.V);
    let NdotV = max(dot(pbr_input.N, V), 0.001);
    let f0 = w.params.w;
    let fresnel = f0 + (1.0 - f0) * pow(1.0 - NdotV, 5.0);
    let R = reflect(-V, pbr_input.N);

    // Reflection and refraction radiance. The ray-traced atlases take over
    // when the compute pass traced this screen tile (reflection alpha = 1);
    // otherwise the analytic sky reflection is the fallback.
    var reflection = sky_radiance(R);
    var traced_refr = vec3<f32>(0.0);
    var has_trace = false;
    if (w.look.y > 0.5 && w.rt.z > 0.5) {
        // Screen UV inside the internal render target, mapped into the RT atlas.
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
        // Ripple normals shift the lookup inside the tile.
        let distort = (rip.xy * 0.16) * vec2<f32>(1.0, 0.7);
        let rt_uv = origin + clamp(local + distort, vec2<f32>(0.004), vec2<f32>(0.996)) / vec2<f32>(cols, rows);
        let rt = textureSampleLevel(reflection_map, reflection_sampler, rt_uv, 0.0);
        if (rt.a > 0.5) {
            has_trace = true;
            reflection = rt.rgb;
            let r2 = textureSampleLevel(refraction_map, refraction_sampler, rt_uv, 0.0);
            let depth = r2.a * 32.0;
            // Water absorbs red first; glass (tint.w = 0) passes light clean.
            let k = exp(-depth * vec3<f32>(0.32, 0.11, 0.085) * w.tint.w);
            traced_refr = r2.rgb * k + w.tint.rgb * (1.0 - k) * w.tint.w;
        }
    }

    let deep = w.tint.rgb * (0.45 + 0.55 * (1.0 - clamp(w.look.x, 0.0, 1.0)));
    var body = mix(deep, w.tint.rgb * (0.35 + 0.65 * clamp(w.look.x, 0.0, 1.0)), clamp(w.look.x, 0.0, 1.0) * 0.55);
    if (has_trace) {
        body = traced_refr;
    }
    // Grazing light reflects more: Schlick with a slight boost for sun glint.
    var surface = mix(body, reflection, clamp(fresnel, 0.0, 1.0));
    // Ripples tilt the surface everywhere: each slope catches a little more
    // or less of the reflected sky, so the sheen follows the ripple pattern
    // even at steep view angles where Fresnel alone is small.
    let sheen = clamp(0.22 + 0.42 * length(rip.xy), 0.0, 0.75);
    surface = mix(surface, reflection, sheen);
    // Seen from above, water still gets the diffuse sky light that the PBR
    // pass gives the ground around it; add a soft sky sheen so a steep view
    // reads as blue-green water and not as dark slate.
    let sky_fill = mix(w.sky_zenith.rgb, w.sky_horizon.rgb, 0.62);
    surface = mix(surface, sky_fill, 0.16);
    // Sun glitter: a tight highlight where the rippled normal mirrors the
    // sun toward the eye. This stays visible with or without the RT atlas.
    let sun_d = normalize(w.sun_dir.xyz);
    let sun_dot = max(dot(normalize(R), sun_d), 0.0);
    let sparkle = pow(sun_dot, 260.0) * 26.0 + pow(sun_dot, 36.0) * 0.9;
    surface += w.sun_colour.rgb * sparkle * w.look.z * clamp(w.params.z, 0.0, 1.0);

    pbr_input.material.base_color = vec4<f32>(surface, 1.0);
    pbr_input.material.perceptual_roughness = clamp(w.look.w, 0.02, 1.0);
    pbr_input.material.metallic = 0.0;
    pbr_input.material.reflectance = vec3<f32>(0.5);

    var out: FragmentOutput;
    let lit = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, lit);
    return out;
}
