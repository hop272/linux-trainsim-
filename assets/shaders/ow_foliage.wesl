// Open World foliage fragment stage (Bevy 0.20).
// All sun/moon/sky light goes through Bevy's PBR, so it is exposed, shadowed
// and energy conserving. Backlit leaves use StandardMaterial diffuse
// transmission rather than light added after the fact.
//
// Rust side needs:
//   * base material: diffuse_transmission > 0.0 (e.g. 0.35), which enables the
//     shader path, plus double_sided: true and cull_mode: None
//   * foliage entities: TransmittedShadowReceiver, or backlight ignores shadows
import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::lights,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
};

// Live weather: x = settled snow cover, y = rain wetness.
@group(3) @binding(102) var<uniform> ow_weather: vec4<f32>;

// Sine-free hash, stable at large coordinates for small cell indices.
fn hash31(p: vec3<f32>) -> f32 {
    var q = fract(p * 0.1031);
    q += dot(q, q.zyx + 31.32);
    return fract((q.x + q.y) * q.z);
}

fn value_noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let x00 = mix(hash31(i), hash31(i + vec3<f32>(1.0, 0.0, 0.0)), u.x);
    let x10 = mix(hash31(i + vec3<f32>(0.0, 1.0, 0.0)), hash31(i + vec3<f32>(1.0, 1.0, 0.0)), u.x);
    let x01 = mix(hash31(i + vec3<f32>(0.0, 0.0, 1.0)), hash31(i + vec3<f32>(1.0, 0.0, 1.0)), u.x);
    let x11 = mix(hash31(i + vec3<f32>(0.0, 1.0, 1.0)), hash31(i + vec3<f32>(1.0, 1.0, 1.0)), u.x);
    return mix(mix(x00, x10, u.y), mix(x01, x11, u.y), u.z);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    let world = pbr_input.world_position.xyz;
    // True card plane, independent of the smoothed crown normals.
    let card_n = normalize(cross(dpdx(world), dpdy(world)));

    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );

    // Both faces keep the mesh's authored (upward/outward) normal, whether or
    // not Bevy already flipped it for the back face.
    if (dot(pbr_input.world_normal, in.world_normal) < 0.0) {
        pbr_input.world_normal = -pbr_input.world_normal;
        pbr_input.N = -pbr_input.N;
    }

    let wet = clamp(ow_weather.y, 0.0, 1.0);
    let snow = clamp(ow_weather.x, 0.0, 1.0);
    // Vertex colour alpha: 0.5 root -> 1.0 tip.
    let crown_h = clamp((in.color.a - 0.5) * 2.0, 0.0, 1.0);

    // Three scales of variation: stand, individual crown, leaf clump.
    let stand = value_noise(world * 0.018);
    let crown = value_noise(world * 0.17);
    let clump = value_noise(world * 1.9);

    var leaf = pbr_input.material.base_color.rgb;
    leaf *= mix(vec3<f32>(0.82, 0.90, 0.86), vec3<f32>(1.14, 1.08, 0.90), stand);
    leaf *= mix(0.86, 1.12, crown);
    // Occasional tired, yellowing clumps.
    let stress = smoothstep(0.66, 0.90, clump * 0.65 + crown * 0.35);
    leaf = mix(leaf, leaf * vec3<f32>(1.45, 1.08, 0.55), stress * 0.6);
    // Younger growth at the tips; mild self-shading deep in the crown.
    leaf *= mix(vec3<f32>(0.80), vec3<f32>(1.08, 1.10, 0.94), crown_h);
    leaf *= mix(1.0, 0.72, wet);

    let up_facing = clamp(pbr_input.world_normal.y * 0.75 + 0.35, 0.0, 1.0);
    let settle = snow * (0.45 + 0.85 * up_facing) * (0.65 + 0.45 * crown_h);
    // Noise breaks snow into clumps instead of an even whitewash.
    let snow_mask = smoothstep(0.15, 0.85, settle + (clump - 0.5) * 0.6 * snow) * 0.92 * step(0.001, snow);
    leaf = mix(leaf, vec3<f32>(0.80, 0.84, 0.90), snow_mask);

    pbr_input.material.base_color = vec4<f32>(leaf, 1.0);

    // Waxy cuticle sheen, faded out on edge-on cards to avoid grey slivers.
    let wet_only = wet * (1.0 - snow_mask);
    let facing = smoothstep(0.15, 0.55, abs(dot(card_n, pbr_input.V)));
    pbr_input.material.reflectance = vec3<f32>(mix(0.28, 0.45, wet_only) * facing * (1.0 - snow_mask));
    pbr_input.material.perceptual_roughness = clamp(
        mix(0.72, 0.38, wet_only) + (clump - 0.5) * 0.2, 0.3, 0.95);
    pbr_input.specular_occlusion = facing * mix(0.15, 1.0, crown_h) * (1.0 - snow_mask);

    // Crown occlusion dims sky light, not direct sun (shadow maps handle that).
    pbr_input.diffuse_occlusion *= mix(0.35, 1.0, crown_h);

    pbr_input.material.diffuse_transmission *= (1.0 - 0.8 * snow_mask) * (1.0 - 0.3 * wet);
    pbr_input.material.thickness = 0.0;

    // Looking toward the sun or moon you see the unlit side of the leaves:
    // turn the normal away from it so the transmitted lobe takes over.
    var sun_d = vec3<f32>(0.0, 1.0, 0.0);
    var best = 0.0;
    for (var i = 0u; i < lights.n_directional_lights; i++) {
        let c = lights.directional_lights[i].color.rgb;
        let lum = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        if (lum > best) {
            best = lum;
            sun_d = lights.directional_lights[i].direction_to_light;
        }
    }
    if (best > 0.0) {
        let back = pow(clamp(dot(-pbr_input.V, sun_d), 0.0, 1.0), 3.0);
        pbr_input.N = normalize(mix(pbr_input.N, -sun_d, back * 0.7) + vec3<f32>(0.0, 0.001, 0.0));
    }

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}