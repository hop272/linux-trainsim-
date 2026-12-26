// Open World foliage fragment stage. It is the standard PBR fragment path
// with one change: the mirror sheen of the PBR material is removed.
// Real leaves scatter light and have almost no specular reflection, but a
// thin alpha card seen edge-on sits at a grazing angle to the eye. There the
// PBR Fresnel term reflects the whole sky and a conifer in shade reads as a
// white-grey cut-out. With zero reflectance, full roughness and no specular
// occlusion term the card keeps its leaf colour, lit by sun and sky only.
import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
};

// Live weather: x = settled snow cover, y = rain wetness.
@group(3) @binding(102) var<uniform> ow_weather: vec4<f32>;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    // A leaf card is a thin two-sided sheet. The PBR path flips the normal
    // on the back face, so a card whose back faces the eye gets a downward
    // normal: no sun, and the lower half of the sky environment (pale blue)
    // instead of leaf colour. Leaves scatter light through the sheet, so
    // both faces keep the same upward-leaning normal.
    if (!is_front) {
        pbr_input.world_normal = -pbr_input.world_normal;
        pbr_input.N = -pbr_input.N;
    }
    // The wind sway weight rides in vertex colour alpha, so the PBR input
    // has multiplied the leaf texture alpha by it. The depth prepass samples
    // the texture alone, so remove the sway factor before alpha masking:
    // otherwise the prepass keeps pixels the main pass discards, blocks the
    // ground behind them and leaves sky-coloured specks in every plant.
    pbr_input.material.base_color.a /= max(in.color.a, 0.001);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );
    pbr_input.material.reflectance = vec3<f32>(0.0);
    pbr_input.material.perceptual_roughness = 1.0;
    pbr_input.specular_occlusion = 0.0;
    // Leaves are translucent: a shaded card must stay green, not take the
    // pale colour of the sky light. Keep a strong share of the leaf colour
    // and a smaller share of the full PBR result (sun, shadows, fog stay).
    var leaf = pbr_input.material.base_color.rgb;
    // The leaf photos carry pale blue-white highlights. Pull them toward the
    // leaf's own green and cap the value so no pixel clips to bright white in
    // sunlight. The tint keeps the card green after this.
    let leaf_lum = dot(leaf, vec3<f32>(0.2126, 0.7152, 0.0722));
    leaf = mix(vec3<f32>(leaf_lum), leaf, 1.18);
    leaf = min(leaf, vec3<f32>(0.52));
    // Rain darkens leaves a little. Settled snow stays on the ground and
    // roofs; it is not mixed into the leaf card, where it turned every tuft
    // into a pale blue-white cap.
    leaf *= 1.0 - 0.22 * clamp(ow_weather.y, 0.0, 1.0);
    let lit = apply_pbr_lighting(pbr_input);
    // `lit` already contains the sun and sky radiance on the leaf colour, so
    // keep the added translucency modest. Scale down instead of clamping the
    // channels one by one: a per-channel clamp pushes a sunlit leaf to flat
    // white, which is what made the moor look covered in pale patches.
    var colour = lit.rgb * 0.70 + leaf * 0.65;
    let peak = max(colour.r, max(colour.g, colour.b));
    colour *= min(1.0, 0.50 / max(peak, 0.0001));
    var out: FragmentOutput;
    out.color = vec4<f32>(colour, lit.a);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
