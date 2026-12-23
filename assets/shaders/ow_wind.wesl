// Open World vegetation wind. The vertex shader mirrors the standard PBR
// mesh vertex shader (decompress, world transform, normals, uv, colour) and
// then moves leaves and grass blades in world space. The sway weight is
// stored in vertex colour alpha (0 at the root, 1 at the tip), so trunks stay
// planted while crowns and blades move. The fragment stage is the normal PBR
// shader: alpha mask, lighting, shadows and fog are unchanged.
import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, decompress_vertex},
    mesh_functions,
    view_transformations::position_world_to_clip,
};

struct WindParams {
    /// Time multiplier: grass is faster than tree crowns.
    speed: f32,
    /// Peak displacement in metres at weight 1.
    strength: f32,
    /// Extra high-frequency flutter in metres.
    flutter: f32,
    /// Wind direction on the ground plane (radians).
    dir: f32,
}

@group(3) @binding(100) var<uniform> wind: WindParams;
// x = time in seconds (same value in the main and prepass stages).
@group(3) @binding(101) var<uniform> clock: vec4<f32>;
// x = settled snow, y = rain wetness, z = fog, w = wind gust amount (0..1.25).
@group(3) @binding(102) var<uniform> ow_weather: vec4<f32>;

@vertex
fn vertex(input: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let v = decompress_vertex(input, input.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(input.instance_index);
    // Bend the leaf normal toward the sky. Thin cards seen edge-on would
    // otherwise sit at a grazing angle to the eye and catch a grey-white
    // sky reflection, so conifers read as white in the distance. Real
    // foliage scatters light through the leaves and has almost no mirror
    // sheen, so a soft upward normal gives the right diffuse look and
    // keeps the cards painted with their leaf colour.
    let card_n = mesh_functions::mesh_normal_local_to_world(v.normal, input.instance_index);
    out.world_normal = normalize(card_n + vec3<f32>(0.0, 1.0, 0.0));
    out.world_position = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(v.position, 1.0));
    out.uv = v.uv;
    out.color = v.color;
    // Stored alpha is 0.5 at the root and 1.0 at the tip.
    let weight = clamp((out.color.w - 0.5) * 2.0, 0.0, 1.0);
    if (weight > 0.001) {
        let p = out.world_position.xyz;
        let t = clock.x * wind.speed;
        // Travelling gust wave across the lineside, plus per-plant phase.
        let phase = p.x * 0.21 + p.z * 0.17;
        let gust_wave = 0.65 + 0.35 * sin(t * 0.37 + phase * 0.4) * cos(t * 0.19 + 1.3);
        // Live wind gusts: wind strength comes from the report, and a slow
        // travelling gust wave (time from the shared clock) makes calm spells
        // and stronger gusts across the lineside.
        let gust_cycle = 0.62
            + 0.38 * sin(clock.x * 0.83 + phase * 0.9) * cos(clock.x * 0.37 + phase * 0.2 + 1.7);
        let gust = gust_wave * gust_cycle * (0.30 + 1.25 * clamp(ow_weather.w, 0.0, 1.3));
        let dir = vec2<f32>(cos(wind.dir), sin(wind.dir));
        let side = vec2<f32>(-dir.y, dir.x);
        let sway = sin(t + phase) + 0.42 * sin(t * 2.13 + phase * 1.7 + p.y * 0.6);
        let cross = cos(t * 0.81 + phase * 1.3) * 0.5;
        let flutter = sin(t * 4.3 + p.x * 2.7 + p.y * 3.1 + p.z * 1.9) * wind.flutter;
        let offset = dir * (sway * wind.strength * gust) + side * (cross * wind.strength * gust);
        out.world_position.x += offset.x * weight + flutter * weight * 0.35;
        out.world_position.z += offset.y * weight + flutter * weight * 0.25;
        out.world_position.y -= abs(sway) * wind.strength * gust * weight * 0.18;
    }
    out.position = position_world_to_clip(out.world_position.xyz);
    return out;
}
