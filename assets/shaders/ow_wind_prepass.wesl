// Open World vegetation wind, prepass and shadow stage. The shadow map (and
// any depth prepass) must move the leaf cards by the same wind offset as the
// main pass, or a swaying crown would cast the shadow of its rest position.
// The vertex stage mirrors Bevy's prepass vertex shader and adds the bend of
// ow_wind.wesl; the fragment stage stays Bevy's own prepass fragment.
import bevy_pbr::{
    prepass::io::{Vertex, VertexOutput, decompress_vertex},
    render::{mesh_functions, view_transformations::position_world_to_clip},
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
    var world_position = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(v.position, 1.0));
    // Stored alpha is 0.5 at the root and 1.0 at the tip.
    let weight = clamp((v.color.w - 0.5) * 2.0, 0.0, 1.0);
    if (weight > 0.001) {
        let p = world_position.xyz;
        let t = clock.x * wind.speed;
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
        world_position.x += offset.x * weight + flutter * weight * 0.35;
        world_position.z += offset.y * weight + flutter * weight * 0.25;
        world_position.y -= abs(sway) * wind.strength * gust * weight * 0.18;
    }
    out.world_position = world_position;
    out.position = position_world_to_clip(world_position.xyz);
@if(VERTEX_NORMALS && NORMAL_PREPASS_OR_DEFERRED_PREPASS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(v.normal, input.instance_index);
@if(VERTEX_UVS_A)
    out.uv = v.uv;
@if(VERTEX_COLORS)
    out.color = v.color;
    return out;
}
