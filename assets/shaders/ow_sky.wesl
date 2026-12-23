// Open World physical sky dome: sun disc and glow, Rayleigh-like gradient,
// warm horizon haze and drifting procedural clouds. All colours are linear
// radiance; bloom and filmic tone mapping run after this pass.
import bevy_pbr::render::forward_io::{FragmentOutput, VertexOutput};
import bevy_pbr::render::mesh_view_bindings::{globals, view};

struct SkyParams {
    sun_dir: vec4<f32>,
    sun_colour: vec4<f32>,
    zenith: vec4<f32>,
    horizon: vec4<f32>,
    ground: vec4<f32>,
    // x = cloud cover (0..1), y = drift speed, z = brightness, w = time (s)
    cloud: vec4<f32>,
};

@group(3) @binding(100) var<uniform> sky: SkyParams;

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

fn cloud_density(p: vec2<f32>) -> f32 {
    var f = 0.0;
    var amp = 0.55;
    var q = p;
    for (var i = 0; i < 4; i++) {
        f += amp * vnoise(q);
        q = q * 2.03 + vec2<f32>(13.7, 7.3);
        amp *= 0.5;
    }
    return f;
}

@fragment
fn fragment(in: VertexOutput) -> FragmentOutput {
    let dir = normalize(in.world_position.xyz - view.world_position);
    let sun = normalize(sky.sun_dir.xyz);
    let up = dir.y;
    let t = pow(clamp(up, 0.0, 1.0), 0.42);
    var col = mix(sky.horizon.rgb, sky.zenith.rgb, t);

    // Direction to the sun on the horizon plane.
    let flat_dir = normalize(vec2<f32>(dir.x, dir.z) + vec2<f32>(1e-5, 0.0));
    let flat_sun = normalize(vec2<f32>(sun.x, sun.z) + vec2<f32>(1e-5, 0.0));
    let sun_h = max(dot(flat_dir, flat_sun), 0.0);
    col += sky.sun_colour.rgb * (pow(sun_h, 3.0) * 0.26 * (1.0 - t) * (1.0 - sky.horizon.w));
    col += sky.sun_colour.rgb * (pow(sun_h, 18.0) * 0.18 * (1.0 - t));

    // Sun glow and disc.
    let sd = max(dot(dir, sun), 0.0);
    let disc = smoothstep(0.99962, 0.99985, sd);
    let glow = pow(sd, 240.0) * 1.6 + pow(sd, 24.0) * 0.22 + pow(sd, 5.0) * 0.06;
    col += sky.sun_colour.rgb * (disc * 46.0 + glow) * (0.25 + 0.75 * sky.cloud.z);

    // Clouds on a flat layer; they fade out near the horizon.
    if (up > 0.015 && sky.cloud.x > 0.005) {
        let dt = globals.time * sky.cloud.y;
        let p = dir.xz / (up + 0.16) * 1.35 + vec2<f32>(dt, dt * 0.37);
        let f = cloud_density(p);
        let cover = sky.cloud.x;
        let lo = 1.0 - cover * 1.65;
        let hi = 1.0 - cover * 1.05;
        let dens = smoothstep(lo, hi, f);
        let lit = sky.sun_colour.rgb * (0.55 + 0.55 * pow(sd, 2.0)) * sky.cloud.z;
        let shade = mix(vec3<f32>(0.42, 0.47, 0.58) * sky.cloud.z, lit * 1.55, smoothstep(hi - 0.12, hi + 0.22, f));
        let fade = smoothstep(0.015, 0.22, up);
        col = mix(col, shade, dens * fade * 0.94);
        // Soft bright edge where the sun lights thin cloud.
        col += sky.sun_colour.rgb * pow(sd, 9.0) * dens * (1.0 - dens) * 0.55 * sky.cloud.z;
    }

    // Below the horizon: ground haze colour.
    col = mix(col, sky.ground.rgb, smoothstep(0.0, -0.05, up));
    return FragmentOutput(vec4<f32>(col, 1.0));
}
