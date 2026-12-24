// Open World physical sky dome: Rayleigh + Henyey-Greenstein Mie scattering,
// Belt of Venus twilight band, domain-warped cumulus clouds with directional
// self-shadowing and silver lining, high wispy cirrus, cratered moon disc with
// phase, colour-varied stars on clear nights and lightning flashes with a bolt.
// All colours are linear radiance; bloom and filmic tone mapping run after.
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

fn fbm4(p: vec2<f32>) -> f32 {
    var f = 0.0;
    var amp = 0.52;
    var q = p;
    for (var i = 0; i < 4; i++) {
        f += amp * vnoise(q);
        // Slight rotation per octave removes axis-aligned cloud streaks.
        q = vec2<f32>(q.x * 1.62 - q.y * 1.24, q.x * 1.24 + q.y * 1.62) + vec2<f32>(13.7, 7.3);
        amp *= 0.50;
    }
    return f;
}

// Returns vec3(density, warped_p.x, warped_p.y).
fn cloud_density_warped(p: vec2<f32>) -> vec3<f32> {
    let warp = vec2<f32>(
        vnoise(p * 0.65 + vec2<f32>(3.1, 7.7)),
        vnoise(p * 0.65 + vec2<f32>(11.4, 2.3)),
    ) - vec2<f32>(0.5);
    let q = p + warp * 0.55;
    return vec3<f32>(fbm4(q), q.x, q.y);
}

fn fbm3(p: vec2<f32>) -> f32 {
    var f = 0.0;
    var amp = 0.56;
    var q = p;
    for (var i = 0; i < 3; i++) {
        f += amp * vnoise(q);
        q = vec2<f32>(q.x * 1.62 - q.y * 1.24, q.x * 1.24 + q.y * 1.62) + vec2<f32>(13.7, 7.3);
        amp *= 0.50;
    }
    return f;
}

fn hg_phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    return (1.0 - g2) / (4.0 * 3.14159265 * pow(max(1.0 + g2 - 2.0 * g * cos_theta, 0.001), 1.5));
}

// Stars: sparse twinkling points with subtle temperature colour variation.
fn star_field(dir: vec3<f32>, time: f32) -> vec3<f32> {
    let up = dir.y;
    if (up < 0.02) {
        return vec3<f32>(0.0);
    }
    let uv = dir.xz / (up + 0.35) * 115.0;
    let cell = floor(uv);
    let f = fract(uv);
    let rnd = hash21(cell);
    let rnd2 = hash21(cell + vec2<f32>(17.3, 9.1));
    let rnd3 = hash21(cell + vec2<f32>(5.7, 23.4));
    let pos = vec2<f32>(0.18 + 0.64 * fract(rnd * 13.7), 0.18 + 0.64 * fract(rnd2 * 29.3));
    let d = length(f - pos);
    let gate = smoothstep(0.77, 0.92, rnd);
    let size = 0.042 + 0.055 * rnd2;
    let twinkle = 0.72 + 0.28 * sin(time * (1.3 + rnd2 * 2.6) + rnd * 40.0);
    let mag = 0.35 + 0.75 * rnd2;
    let fade = smoothstep(0.02, 0.30, up);
    let tint = mix(vec3<f32>(0.76, 0.86, 1.0), vec3<f32>(1.0, 0.90, 0.76), rnd3);
    return tint * (smoothstep(size, 0.0, d) * gate * twinkle * mag * fade);
}

@fragment
fn fragment(in: VertexOutput) -> FragmentOutput {
    let dir = normalize(in.world_position.xyz - view.world_position);
    let sun = normalize(sky.sun_dir.xyz);
    let up = dir.y;
    let t = pow(clamp(up, 0.0, 1.0), 0.48);
    let rayleigh_t = pow(clamp(up, 0.0, 1.0), 0.26);

    // Wavelength-dependent Rayleigh scattering (blue sky, red sunsets).
    // Rayleigh optical depth scales as 1 / wavelength^4.
    let blue   = 0.022 * pow(1.0 / 0.47, 4.0);
    let green  = 0.022 * pow(1.0 / 0.55, 4.0);
    let red    = 0.022 * pow(1.0 / 0.65, 4.0);
    let scat   = vec3<f32>(blue, green, red);
    let sky_depth = 8.0 * (1.0 - rayleigh_t);
    let trans   = exp(-sky_depth * scat);
    var col = sky.zenith.rgb * trans;

    // Horizon glow from multiple scattering along the long low path.
    col = mix(col, sky.horizon.rgb * 1.12, (1.0 - rayleigh_t) * 0.28);

    // Direction to the sun on the horizon plane.
    let flat_dir = normalize(vec2<f32>(dir.x, dir.z) + vec2<f32>(1e-5, 0.0));
    let flat_sun = normalize(vec2<f32>(sun.x, sun.z) + vec2<f32>(1e-5, 0.0));
    let sun_h = max(dot(flat_dir, flat_sun), 0.0);
    let sd = max(dot(dir, sun), 0.0);

    // Physical Mie forward scattering around the sun and warm twilight glow.
    let mie = hg_phase(sd, 0.76) * 0.26 * (0.25 + 0.75 * sky.cloud.z);
    let sun_above = smoothstep(-0.14, 0.02, sun.y);
    let low_sun = sun_above * (1.0 - smoothstep(0.0, 0.38, max(sun.y, 0.0)));
    col += sky.sun_colour.rgb * mie * (0.45 + 0.85 * (1.0 - t));
    col += sky.sun_colour.rgb * (pow(sun_h, 3.0) * 0.32 * (1.0 - t) * (1.0 - sky.horizon.w));
    col += sky.sun_colour.rgb * (pow(sun_h, 12.0) * 0.28 * (1.0 - t));

    // Anti-solar Belt of Venus: soft rose band opposite a low sun.
    if (low_sun > 0.02 && up > -0.02 && up < 0.32) {
        let anti = max(-dot(flat_dir, flat_sun), 0.0);
        let belt = smoothstep(0.02, 0.11, up) * smoothstep(0.32, 0.12, up);
        col += vec3<f32>(0.55, 0.28, 0.42) * anti * belt * low_sun * 0.22 * sky.cloud.z;
    }

    // Stars and cratered moon sit behind the clouds.
    let star_amt = sky.night.x * (1.0 - sky.cloud.x * 0.96);
    if (star_amt > 0.01 && up > 0.02) {
        let s = star_field(dir, globals.time);
        col += s * star_amt * 2.8;
        // Faint Milky Way dust band across dark skies.
        let mw = vnoise(dir.xz * 4.5 + vec2<f32>(2.0, 7.0)) * vnoise(dir.xz * 9.0 + vec2<f32>(5.1, 1.3));
        col += vec3<f32>(0.055, 0.068, 0.105) * star_amt * mw * smoothstep(0.02, 0.35, up);
    }
    let moon = normalize(sky.moon_dir.xyz);
    let moon_vis = sky.moon_dir.w;
    if (moon_vis > 0.005) {
        let md = max(dot(dir, moon), 0.0);
        let right = normalize(cross(moon, vec3<f32>(0.0, 1.0, 0.0)) + vec3<f32>(1e-4, 0.0, 0.0));
        let upv = cross(moon, right);
        let off = vec2<f32>(dot(dir, right), dot(dir, upv)) / 0.040;
        let rr = length(off);
        let disc = smoothstep(1.0, 0.88, rr);
        let term = 1.0 - 2.0 * clamp(sky.night.z, 0.0, 1.0);
        let limb = sqrt(max(1.0 - off.y * off.y, 0.0));
        let lit = smoothstep(term - 0.10, term + 0.10, -off.x / max(limb, 0.08));
        // Subtle lunar Maria shading and limb darkening.
        let maria = 0.78 + 0.28 * fbm4(off * 2.4 + vec2<f32>(3.2, 1.7));
        let limb_dark = 0.72 + 0.28 * sqrt(max(1.0 - min(rr * rr, 1.0), 0.0));
        let moon_col = vec3<f32>(0.92, 0.95, 1.0);
        col += moon_col * (pow(md, 900.0) * 1.2 + pow(md, 80.0) * 0.18) * moon_vis * sky.night.y;
        col += moon_col * disc * (0.06 + 0.94 * lit) * maria * limb_dark * moon_vis * sky.night.y * 3.2;
    }

    // Crisp sun disc and layered corona.
    let disc = smoothstep(0.99962, 0.99986, sd);
    let glow = pow(sd, 320.0) * 1.9 + pow(sd, 28.0) * 0.24 + pow(sd, 5.0) * 0.055;
    col += sky.sun_colour.rgb * (disc * 48.0 + glow) * (0.22 + 0.78 * sky.cloud.z);

    // Clouds: high wispy cirrus plus self-shadowed lower cumulus deck.
    if (up > 0.015 && sky.cloud.x > 0.005) {
        let dt = globals.time * sky.cloud.y;
        let cover = sky.cloud.x;
        let fade = smoothstep(0.015, 0.22, up);

        // High cirrus streaks.
        let cp = dir.xz / (up + 0.24) * 2.1 + vec2<f32>(dt * 0.45, dt * 0.18);
        let cirrus_n = fbm4(cp * vec2<f32>(1.6, 0.65) + vec2<f32>(4.2, 9.1));
        let cirrus = smoothstep(0.58 - cover * 0.18, 0.88, cirrus_n) * (1.0 - cover * 0.45);
        let cirrus_col = mix(sky.horizon.rgb * 1.15, sky.sun_colour.rgb * 1.25, 0.35 + 0.45 * pow(sd, 3.0)) * sky.cloud.z;
        col = mix(col, cirrus_col, cirrus * fade * 0.36);

        // Lower cumulus deck with directional sun self-shadowing.
        let p = dir.xz / (up + 0.15) * 1.32 + vec2<f32>(dt, dt * 0.37);
        let cw = cloud_density_warped(p);
        let f = cw.x;
        let lo = 1.0 - cover * 1.62;
        let hi = 1.0 - cover * 1.02;
        let dens = smoothstep(lo, hi, f);
        if (dens > 0.002) {
            let sun_step = normalize(flat_sun) * 0.20;
            // Reuse the same domain warp and rotation so shadow edges match the cloud.
            let f_sun = fbm3(cw.yz + sun_step);
            // Sunlit top where density drops toward the sun; cool shadowed base.
            let light_t = clamp(0.55 + (f - f_sun) * 2.6, 0.0, 1.0);
            let lit = sky.sun_colour.rgb * (0.72 + 0.55 * pow(sd, 2.0)) * sky.cloud.z * 1.45;
            let shadow_col = mix(sky.zenith.rgb * 0.55, vec3<f32>(0.34, 0.40, 0.52), 0.55) * sky.cloud.z;
            let shade = mix(shadow_col, lit, smoothstep(0.18, 0.90, light_t));
            col = mix(col, shade, dens * fade * 0.95);
            // Silver-lining forward scatter around thin sunlit cloud edges.
            let silver = hg_phase(sd, 0.65) * dens * (1.0 - dens) * 1.25 * sky.cloud.z;
            col += sky.sun_colour.rgb * silver * fade;
            // Warm sunrise and sunset under-lighting on clouds near the sun.
            let low_band = low_sun * (0.45 + 0.55 * sun_h);
            col += vec3<f32>(1.0, 0.44, 0.18) * dens * low_band * max(sky.horizon.w, 0.65) * 0.38 * fade;
        }
    }

    // Lightning: sky and cloud deck flash with a jagged bolt at strike azimuth.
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

    // Below the horizon: smooth ground haze colour.
    col = mix(col, sky.ground.rgb, smoothstep(0.01, -0.05, up));
    return FragmentOutput(vec4<f32>(col, 1.0));
}
