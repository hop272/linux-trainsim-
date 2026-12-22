// OpenRails ground detail: the route TERRTEX texture supplies the broad
// colour, and a second tiling detail texture ("microtex") breaks up the blur
// up close. This mirrors the OpenRails terrain shader, which multiplies the
// base terrain colour by the overlay sample. In snow the route SNOW base and
// SNOW microtex replace both maps.
import bevy_pbr::render::{
    forward_io::{FragmentOutput, VertexOutput},
    mesh_view_bindings::view,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
};

@group(3) @binding(100) var<uniform> overlay_scale: f32;
@group(3) @binding(101) var overlay_texture: texture_2d<f32>;
@group(3) @binding(102) var overlay_sampler: sampler;
@group(3) @binding(103) var<uniform> snow_amount: f32;
@group(3) @binding(104) var snow_texture: texture_2d<f32>;
@group(3) @binding(105) var snow_sampler: sampler;
@group(3) @binding(106) var snow_overlay_texture: texture_2d<f32>;
@group(3) @binding(107) var snow_overlay_sampler: sampler;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );

    // Day and snow base colours, blended by the live snow cover amount.
    // Negative view mip bias matches the reduced FSR render target resolution.
    let day_base = pbr_input.material.base_color.rgb;
    let snow_base = textureSampleBias(snow_texture, snow_sampler, in.uv, view.mip_bias).rgb;
    let blend = clamp(snow_amount, 0.0, 1.0);
    let base_rgb = mix(day_base, snow_base, blend);

    // Detail texture, tiled at overlay_scale times the terrain UV.
    let day_overlay = textureSampleBias(
        overlay_texture,
        overlay_sampler,
        in.uv * overlay_scale,
        view.mip_bias,
    ).rgb;
    let snow_overlay = textureSampleBias(
        snow_overlay_texture,
        snow_overlay_sampler,
        in.uv * overlay_scale,
        view.mip_bias,
    ).rgb;
    let overlay = mix(day_overlay, snow_overlay, blend);
    // The route microtex is mid grey around 0.5 with a *2 boost in OpenRails.
    // Rebuild that boost after linearisation so a neutral texel leaves the
    // base terrain colour unchanged.
    let detail = clamp(
        pow(max(overlay, vec3<f32>(0.001)), vec3<f32>(1.0 / 2.2)) * 2.0,
        vec3<f32>(0.35),
        vec3<f32>(1.9),
    );
    pbr_input.material.base_color = vec4<f32>(base_rgb * detail, 1.0);

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
