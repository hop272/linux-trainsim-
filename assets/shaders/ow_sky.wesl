// Open World physical sky dome: sun disc and glow, Rayleigh-like gradient,
// warm sunrise and sunset haze, moon disc with phase, stars on clear nights,
// drifting procedural clouds and lightning flashes with a bolt. All colours
// are linear radiance; bloom and filmic tone mapping run after this pass.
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
    // xyz = direction to the moon, w = moon light visibility (0..1)
    moon_dir: vec4<f32>,
    // x = flash brightness, y = bolt azimuth (rad), z = bolt seed, w = bolt on
    flash: vec4<f32>,
    // x = star visibility, y = moon disc brightness, z = moon phase, w = unused
    night: vec4<f32>,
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

// Stars: a sparse set of points on a flattened direction grid, each with its
// own brightness and a slow twinkle. Fade out near the horizon.
fn star_field(dir: vec3<f32>, time: f32) -> f32 {
    let up = dir.y;
    if (up < 0.02) {
        return 0.0;
    }
    let uv = dir.xz / (up + 0.35) * 115.0;
    let cell = floor(uv);
    let f = fract(uv);
    let rnd = hash21(cell);
    let rnd2 = hash21(cell + vec2<f32>(17.3, 9.1));
    let pos = vec2<f32>(0.18 + 0.64 * fract(rnd * 13.7), 0.18 + 0.64 * fract(rnd2 * 29.3));
    let d = length(f - pos);
    let gate = smoothstep(0.78, 0.92, rnd);
    let size = 0.045 + 0.05 * rnd2;
    let twinkle = 0.72 + 0.28 * sin(time * (1.3 + rnd2 * 2.6) + rnd * 40.0);
    let mag = 0.35 + 0.65 * rnd2;
    let fade = smoothstep(0.02, 0.30, up);
    return smoothstep(size, 0.0, d) * gate * twinkle * mag * fade;
}

@fragment
fn fragment(in: VertexOutput) -> FragmentOutput {
    let dir = normalize(in.world_position.xyz - view.world_position);
    let sun = normalize(sky.sun_dir.xyz);
    let up = dir.y;
    // A steeper curve keeps a pale horizon band under a much deeper blue
    // zenith, so the sky never reads as one flat grey-blue sheet.
    let t = pow(clamp(up, 0.0, 1.0), 0.55);
    var col = mix(sky.horizon.rgb, sky.zenith.rgb, t);

    // Direction to the sun on the horizon plane. The sun side of the horizon
    // carries a warm glow at sunrise and sunset, and a faint bright lift by day.
    let flat_dir = normalize(vec2<f32>(dir.x, dir.z) + vec2<f32>(1e-5, 0.0));
    let flat_sun = normalize(vec2<f32>(sun.x, sun.z) + vec2<f32>(1e-5, 0.0));
    let sun_h = max(dot(flat_dir, flat_sun), 0.0);
    let low_sun = sky.horizon.w;
    col += sky.sun_colour.rgb * (pow(sun_h, 3.0) * 0.24 * (1.0 - t) * (0.25 + 0.75 * low_sun));
    col += sky.sun_colour.rgb * (pow(sun_h, 18.0) * 0.24 * (1.0 - t));

    // Stars and moon sit behind the clouds.
    let star_amt = sky.night.x * (1.0 - sky.cloud.x * 0.96);
    if (star_amt > 0.01 && up > 0.02) {
        let s = star_field(dir, globals.time);
        let tw = 0.85 + 0.15 * sin(globals.time * 3.1 + dir.x * 47.0 + dir.z * 31.0);
        col += vec3<f32>(0.82, 0.88, 1.0) * s * star_amt * tw * 2.6;
        // A faint band of unresolved stars across the sky.
        col += vec3<f32>(0.05, 0.06, 0.09) * star_amt * vnoise(dir.xz * 4.5 + vec2<f32>(2.0, 7.0)) * smoothstep(0.02, 0.35, up);
    }
    let moon = normalize(sky.moon_dir.xyz);
    let moon_vis = sky.moon_dir.w;
    if (moon_vis > 0.005) {
        let md = max(dot(dir, moon), 0.0);
        // Tangent frame around the moon for the disc and its phase.
        let right = normalize(cross(moon, vec3<f32>(0.0, 1.0, 0.0)) + vec3<f32>(1e-4, 0.0, 0.0));
        let upv = cross(moon, right);
        let off = vec2<f32>(dot(dir, right), dot(dir, upv)) / 0.040;
        let rr = length(off);
        let disc = smoothstep(1.0, 0.88, rr);
        let term = 1.0 - 2.0 * clamp(sky.night.z, 0.0, 1.0);
        let limb = sqrt(max(1.0 - off.y * off.y, 0.0));
        let lit = smoothstep(term - 0.10, term + 0.10, -off.x / max(limb, 0.08));
        let moon_col = vec3<f32>(0.92, 0.95, 1.0);
        // Soft halo plus the lit part of the disc.
        col += moon_col * (pow(md, 900.0) * 1.2 + pow(md, 90.0) * 0.16) * moon_vis * sky.night.y;
        col += moon_col * disc * (0.08 + 0.92 * lit) * moon_vis * sky.night.y * 3.2;
    }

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
        let lit = sky.sun_colour.rgb * (0.45 + 0.45 * pow(sd, 2.0)) * sky.cloud.z;
        // Keep the sunlit cloud tops bright but below clipping, so white
        // clouds still show their shaded undersides and wispy edges.
        let shade = mix(vec3<f32>(0.38, 0.43, 0.54) * sky.cloud.z, lit * 1.10, smoothstep(hi - 0.12, hi + 0.22, f));
        let fade = smoothstep(0.015, 0.22, up);
        col = mix(col, shade, dens * fade * 0.94);
        // Soft bright edge where the sun lights thin cloud.
        col += sky.sun_colour.rgb * pow(sd, 9.0) * dens * (1.0 - dens) * 0.45 * sky.cloud.z;
        // Warm sunrise and sunset glow on the clouds near the sun.
        let low_band = (1.0 - smoothstep(0.0, 0.42, sun.y)) * (0.35 + 0.65 * sun_h) * low_sun;
        col += vec3<f32>(0.95, 0.38, 0.16) * dens * low_band * 0.38;
    }

    // Lightning: the whole sky and cloud deck flash, and a jagged bolt runs
    // down from the cloud base at the strike azimuth.
    if (sky.flash.x > 0.002) {
        let f = sky.flash.x;
        col += vec3<f32>(0.72, 0.80, 1.0) * f * (0.07 + 0.26 * sky.cloud.x);
        if (sky.flash.w > 0.01) {
            let az = atan2(dir.x, dir.z);
            var da = az - sky.flash.y;
            da = atan2(sin(da), cos(da));
            let el = asin(clamp(dir.y, -1.0, 1.0));
            let seed = sky.flash.z;
            let k1 = sin(el * 17.0 + seed * 11.0) * 0.055 + sin(el * 43.0 + seed * 23.0) * 0.024;
            let k2 = (hash21(vec2<f32>(floor(el * 9.0 + seed * 3.0), seed * 5.0)) - 0.5) * 0.07;
            let d = abs(da - k1 - k2);
            let line = smoothstep(0.022, 0.0, d);
            let core = smoothstep(0.007, 0.0, d);
            let span = smoothstep(0.015, 0.12, el) * smoothstep(0.95, 0.42, el);
            col += vec3<f32>(0.72, 0.80, 1.0) * line * span * f * 16.0 * sky.flash.w;
            col += vec3<f32>(1.0, 1.0, 1.0) * core * span * f * 26.0 * sky.flash.w;
        }
    }

    // Below the horizon: distant haze, close to the horizon sky so the edge
    // of the loaded ground fades into haze instead of a dark earth band.
    let below = mix(sky.horizon.rgb, sky.ground.rgb, 0.10);
    col = mix(col, below, smoothstep(0.0, -0.04, up));
    return FragmentOutput(vec4<f32>(col, 1.0));
}
