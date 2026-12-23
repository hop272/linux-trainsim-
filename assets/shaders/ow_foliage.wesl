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
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );
    pbr_input.material.reflectance = vec3<f32>(0.0);
    pbr_input.material.perceptual_roughness = 1.0;
    pbr_input.specular_occlusion = 0.0;
    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
