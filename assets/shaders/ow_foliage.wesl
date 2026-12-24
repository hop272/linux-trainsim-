// Open World foliage fragment stage. Uses real PBR sun/moon/shadow lighting
// with soft two-sided leaf scattering, height-based crown ambient occlusion,
// organic world-space colour variation and view-dependent backlit translucency.
// Mirror sheen stays off on dry leaves so thin alpha cards never flash grey at
// grazing angles; rain adds a gentle wet darkening and slight sheen, and snow
// settles preferentially on upward-facing tips.
import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::lights,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
};

// Live weather: x = settled snow cover, y = rain wetness.
@group(3) @binding(102) var<uniform> ow_weather: vec4<f32>;

fn hash21(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

fn leaf_variation(world_xz: vec2<f32>) -> f32 {
    let i = floor(world_xz * 0.065);
    let f = fract(world_xz * 0.065);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    // Thin two-sided leaf cards keep an upward-leaning normal on both faces so
    // back faces are lit softly by the sky instead of turning black or blue.
    if (!is_front) {
        pbr_input.world_normal = -pbr_input.world_normal;
        pbr_input.N = -pbr_input.N;
    }
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );

    let world = pbr_input.world_position.xyz;
    let wet = clamp(ow_weather.y, 0.0, 1.0);
    let snow = clamp(ow_weather.x, 0.0, 1.0);

    // Subtle organic hue/brightness breakup so woods never look stamped.
    let v = leaf_variation(world.xz);
    var leaf = pbr_input.material.base_color.rgb;
    leaf *= mix(vec3<f32>(0.86, 0.90, 0.80), vec3<f32>(1.14, 1.10, 0.92), v);

    // Height/tip gradient encoded in vertex colour alpha (0.5 root -> 1.0 tip):
    // inner/lower foliage sits in deeper shade; outer tips catch more light.
    let crown_h = clamp((in.color.a - 0.5) * 2.0, 0.0, 1.0);
    let ao = mix(0.68, 1.10, crown_h);
    leaf *= ao;

    // Rain deepens leaf colour; snow settles mostly on upper-facing clusters.
    leaf *= mix(1.0, 0.72, wet);
    let up_facing = clamp(pbr_input.world_normal.y * 0.75 + 0.35, 0.0, 1.0);
    let snow_mask = clamp(snow * (0.45 + 0.85 * up_facing) * (0.65 + 0.45 * crown_h), 0.0, 0.92);
    leaf = mix(leaf, vec3<f32>(0.88, 0.92, 0.97), snow_mask);

    pbr_input.material.base_color = vec4<f32>(leaf, 1.0);
    // Zero mirror sheen on dry leaves prevents grazing-angle grey cut-outs;
    // rain adds a subtle damp gloss.
    pbr_input.material.reflectance = vec3<f32>(0.08 * wet * (1.0 - snow_mask));
    pbr_input.material.perceptual_roughness = mix(0.95, 0.52, wet * (1.0 - snow_mask));
    pbr_input.specular_occlusion = mix(0.0, 0.55, wet * (1.0 - snow_mask));

    // Real sun/moon/shadow PBR lighting.
    let lit = apply_pbr_lighting(pbr_input);

    // Soft wrap-around sky/bounce fill scaled strictly by the real ambient
    // light so shaded foliage stays lush and green by day and dark at night.
    let bounce = lights.ambient_color.rgb * leaf * (0.38 + 0.25 * crown_h);

    // Backlit subsurface translucency when looking toward the sun through leaves.
    var sss = vec3<f32>(0.0);
    if (lights.n_directional_lights > 0u) {
        let dir_light = lights.directional_lights[0];
        let sun_d = normalize(dir_light.direction_to_light);
        let view_d = normalize(pbr_input.V);
        let back = pow(clamp(dot(-view_d, sun_d), 0.0, 1.0), 3.0);
        let wrap = clamp((dot(pbr_input.N, sun_d) + 0.65) / 1.65, 0.0, 1.0);
        let sss_tint = mix(leaf * vec3<f32>(1.15, 1.25, 0.72), vec3<f32>(0.85, 0.90, 0.98), snow_mask * 0.7);
        // Scale by a modest fraction of directional light (in linear lux-scaled units).
        sss = sss_tint * dir_light.color.rgb * (back * 0.08 + wrap * 0.025) * (0.5 + 0.5 * crown_h) * (1.0 - 0.5 * snow_mask);
    }

    var out: FragmentOutput;
    out.color = vec4<f32>(lit.rgb + bounce + sss, lit.a);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
