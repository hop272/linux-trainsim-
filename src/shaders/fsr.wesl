// FidelityFX Super Resolution 1 spatial upscaling (EASU) and sharpening
// (RCAS), ported to WGSL for Bevy Material2d.
//
// Derived from AMD FidelityFX FSR1 ffx_fsr1.h (MIT licence,
// Copyright (C) 2021 Advanced Micro Devices, Inc.). The EASU and RCAS maths
// is unchanged. EASU reads its 12 taps with textureSample so that it works on
// every Vulkan driver and with an sRGB source texture. RCAS needs the upscaled
// 3x3 cross, so this single pass evaluates EASU at the centre and four
// neighbours and then applies the RCAS sharpening.
//
// Uniform meanings:
//   enabled  1.0 = run EASU (only when output is larger than input)
//   sharpness  RCAS lobe amount 0.0..1.0 (0 = off, 1 = AMD maximum). This is
//            the final lobe scale, the same role as con.x in AMD RCAS.
// At native resolution (output == input, or enabled == 0) EASU is skipped:
// the shader reads source texels directly at their centres. With sharpness 0
// that is a clean pass-through with no filtering.

import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;

struct FsrParams {
    input_width: f32,
    input_height: f32,
    output_width: f32,
    output_height: f32,
    sharpness: f32,
    enabled: f32,
    _pad0: f32,
    _pad1: f32,
}

@group(2) @binding(0) var<uniform> params: FsrParams;
@group(2) @binding(1) var source_tex: texture_2d<f32>;
@group(2) @binding(2) var source_sampler: sampler;

fn saturate(x: f32) -> f32 {
    return clamp(x, 0.0, 1.0);
}

fn to_srgb(c: f32) -> f32 {
    let v = max(c, 0.0);
    if (v <= 0.0031308) {
        return v * 12.92;
    }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

fn to_linear(c: f32) -> f32 {
    let v = max(c, 0.0);
    if (v <= 0.04045) {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

fn to_srgb3(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(to_srgb(c.r), to_srgb(c.g), to_srgb(c.b));
}

fn to_linear3(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(to_linear(c.r), to_linear(c.g), to_linear(c.b));
}

fn min3(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>) -> vec3<f32> {
    return min(a, min(b, c));
}

fn max3(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>) -> vec3<f32> {
    return max(a, max(b, c));
}

fn min3f(a: f32, b: f32, c: f32) -> f32 {
    return min(a, min(b, c));
}

fn max3f(a: f32, b: f32, c: f32) -> f32 {
    return max(a, max(b, c));
}

struct FsrTap {
    aC: vec3<f32>,
    aW: f32,
}

struct FsrSet {
    dir: vec2<f32>,
    len: f32,
}

fn match_set(pp: vec2<f32>, biS: bool, biT: bool, biU: bool, biV: bool) -> f32 {
    if (biS) {
        return (1.0 - pp.x) * (1.0 - pp.y);
    } else if (biT) {
        return pp.x * (1.0 - pp.y);
    } else if (biU) {
        return (1.0 - pp.x) * pp.y;
    } else if (biV) {
        return pp.x * pp.y;
    }
    return 0.0;
}

fn fsr_easu_tap(
    fsr: FsrTap,
    off: vec2<f32>,
    dir: vec2<f32>,
    len: vec2<f32>,
    lob: f32,
    clp: f32,
    c: vec3<f32>,
) -> FsrTap {
    var out = fsr;
    var v: vec2<f32>;
    v.x = off.x * dir.x + off.y * dir.y;
    v.y = off.x * (-dir.y) + off.y * dir.x;
    v = v * len;
    var d2 = v.x * v.x + v.y * v.y;
    d2 = min(d2, clp);
    var wB = 2.0 / 5.0 * d2 - 1.0;
    var wA = lob * d2 - 1.0;
    wB = wB * wB;
    wA = wA * wA;
    wB = 25.0 / 16.0 * wB - (25.0 / 16.0 - 1.0);
    let w = wB * wA;
    out.aC = out.aC + c * w;
    out.aW = out.aW + w;
    return out;
}

fn fsr_easu_set(
    fsr: FsrSet,
    pp: vec2<f32>,
    biS: bool,
    biT: bool,
    biU: bool,
    biV: bool,
    lA: f32,
    lB: f32,
    lC: f32,
    lD: f32,
    lE: f32,
) -> FsrSet {
    var out = fsr;
    let w = match_set(pp, biS, biT, biU, biV);
    let dc = lD - lC;
    let cb = lC - lB;
    var lenX = max(abs(dc), abs(cb));
    let safeX = max(lenX, 1e-6);
    let dirX = lD - lB;
    out.dir.x = out.dir.x + dirX * w;
    lenX = saturate(abs(dirX) / safeX);
    lenX = lenX * lenX;
    out.len = out.len + lenX * w;

    let ec = lE - lC;
    let ca = lC - lA;
    var lenY = max(abs(ec), abs(ca));
    let safeY = max(lenY, 1e-6);
    let dirY = lE - lA;
    out.dir.y = out.dir.y + dirY * w;
    lenY = saturate(abs(dirY) / safeY);
    lenY = lenY * lenY;
    out.len = out.len + lenY * w;
    return out;
}

// One source texel at integer texel position `texel`, in display (sRGB) values.
fn source_tap(texel: vec2<f32>, inputSize: vec2<f32>) -> vec3<f32> {
    let c = clamp(texel, vec2<f32>(0.0), inputSize - vec2<f32>(1.0));
    let uv = (c + vec2<f32>(0.5)) / inputSize;
    return to_srgb3(textureSample(source_tex, source_sampler, uv).rgb);
}

// EASU at one output pixel centre `op`, in display (sRGB) values.
// `op` is in output pixel units (pixel index + 0.5). The upscale ratio is
// outputSize / inputSize. FSR1 maps the output pixel centre to the input
// texel grid as ((op / outputSize) * inputSize - 0.5), where integer indices
// are source texel centres. `source_tap` then samples (texel + 0.5) /
// inputSize, the exact texel centre. Both offsets are needed: a missing 0.5
// shifts or blurs every edge.
fn fsr_easu_srgb(op: vec2<f32>, inputSize: vec2<f32>, outputSize: vec2<f32>) -> vec3<f32> {
    // Position of 'f' in source texel units (texel centres at integers).
    var pp: vec2<f32> = (op / outputSize) * inputSize - 0.5;
    let fp: vec2<f32> = floor(pp);
    pp = pp - fp;

    // 12-tap kernel.
    //    b c
    //  e f g h
    //  i j k l
    //    n o
    let b = source_tap(fp + vec2<f32>(0.0, -1.0), inputSize);
    let c = source_tap(fp + vec2<f32>(1.0, -1.0), inputSize);
    let e = source_tap(fp + vec2<f32>(-1.0, 0.0), inputSize);
    let f = source_tap(fp + vec2<f32>(0.0, 0.0), inputSize);
    let g = source_tap(fp + vec2<f32>(1.0, 0.0), inputSize);
    let h = source_tap(fp + vec2<f32>(2.0, 0.0), inputSize);
    let i = source_tap(fp + vec2<f32>(-1.0, 1.0), inputSize);
    let j = source_tap(fp + vec2<f32>(0.0, 1.0), inputSize);
    let k = source_tap(fp + vec2<f32>(1.0, 1.0), inputSize);
    let l = source_tap(fp + vec2<f32>(2.0, 1.0), inputSize);
    let n = source_tap(fp + vec2<f32>(0.0, 2.0), inputSize);
    let o = source_tap(fp + vec2<f32>(1.0, 2.0), inputSize);

    // Simplest multi-channel approximate luma (luma times 2).
    let bL = b.b * 0.5 + (b.r * 0.5 + b.g);
    let cL = c.b * 0.5 + (c.r * 0.5 + c.g);
    let eL = e.b * 0.5 + (e.r * 0.5 + e.g);
    let fL = f.b * 0.5 + (f.r * 0.5 + f.g);
    let gL = g.b * 0.5 + (g.r * 0.5 + g.g);
    let hL = h.b * 0.5 + (h.r * 0.5 + h.g);
    let iL = i.b * 0.5 + (i.r * 0.5 + i.g);
    let jL = j.b * 0.5 + (j.r * 0.5 + j.g);
    let kL = k.b * 0.5 + (k.r * 0.5 + k.g);
    let lL = l.b * 0.5 + (l.r * 0.5 + l.g);
    let nL = n.b * 0.5 + (n.r * 0.5 + n.g);
    let oL = o.b * 0.5 + (o.r * 0.5 + o.g);

    // Accumulate direction and length for bilinear interpolation.
    var fsr: FsrSet;
    fsr.dir = vec2<f32>(0.0, 0.0);
    fsr.len = 0.0;
    fsr = fsr_easu_set(fsr, pp, true, false, false, false, bL, eL, fL, gL, jL);
    fsr = fsr_easu_set(fsr, pp, false, true, false, false, cL, fL, gL, hL, kL);
    fsr = fsr_easu_set(fsr, pp, false, false, true, false, fL, iL, jL, kL, nL);
    fsr = fsr_easu_set(fsr, pp, false, false, false, true, gL, jL, kL, lL, oL);

    // Normalize and cleanup close to zero.
    let dir2 = fsr.dir * fsr.dir;
    let dirR0 = dir2.x + dir2.y;
    let zro = dirR0 < 1.0 / 32768.0;
    let dirR = select(1.0 / sqrt(max(dirR0, 1e-12)), 1.0, zro);
    if (zro) {
        fsr.dir.x = 1.0;
    }
    fsr.dir = fsr.dir * dirR;
    // Transform from {0 to 2} to {0 to 1} range, and shape with square.
    fsr.len = fsr.len * 0.5;
    fsr.len = fsr.len * fsr.len;

    // Stretch kernel {1.0 vert|horz, to sqrt(2.0) on diagonal}.
    let stretch = (fsr.dir.x * fsr.dir.x + fsr.dir.y * fsr.dir.y)
        / max(max(abs(fsr.dir.x), abs(fsr.dir.y)), 1e-6);
    let len2 = vec2<f32>(1.0 + (stretch - 1.0) * fsr.len, 1.0 - 0.5 * fsr.len);
    let lob = 0.5 + ((1.0 / 4.0 - 0.04) - 0.5) * fsr.len;
    let clp = 1.0 / lob;

    // Min/max of the four nearest taps.
    let min4 = min(min3(f, g, j), k);
    let max4 = max(max3(f, g, j), k);

    var fsr2: FsrTap;
    fsr2.aC = vec3<f32>(0.0, 0.0, 0.0);
    fsr2.aW = 0.0;
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(0.0, -1.0) - pp, fsr.dir, len2, lob, clp, b);
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(1.0, -1.0) - pp, fsr.dir, len2, lob, clp, c);
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(-1.0, 1.0) - pp, fsr.dir, len2, lob, clp, i);
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(0.0, 1.0) - pp, fsr.dir, len2, lob, clp, j);
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(0.0, 0.0) - pp, fsr.dir, len2, lob, clp, f);
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(-1.0, 0.0) - pp, fsr.dir, len2, lob, clp, e);
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(1.0, 1.0) - pp, fsr.dir, len2, lob, clp, k);
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(2.0, 1.0) - pp, fsr.dir, len2, lob, clp, l);
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(1.0, 2.0) - pp, fsr.dir, len2, lob, clp, o);
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(0.0, 2.0) - pp, fsr.dir, len2, lob, clp, n);
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(1.0, 0.0) - pp, fsr.dir, len2, lob, clp, g);
    fsr2 = fsr_easu_tap(fsr2, vec2<f32>(2.0, 0.0) - pp, fsr.dir, len2, lob, clp, h);

    return min(max4, max(min4, fsr2.aC / max(fsr2.aW, 1e-6)));
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let outputSize = vec2<f32>(params.output_width, params.output_height);
    let inputSize = vec2<f32>(params.input_width, params.input_height);
    let upscaling = params.enabled >= 0.5
        && (outputSize.x > inputSize.x + 0.5 || outputSize.y > inputSize.y + 0.5);
    let amount = clamp(params.sharpness, 0.0, 1.0);

    if (!upscaling && amount <= 0.0) {
        // Native resolution with sharpening off: clean pass-through. No EASU,
        // no RCAS, no sRGB round trip.
        return textureSample(source_tex, source_sampler, in.uv);
    }

    let pixel = floor(in.uv * outputSize);
    let pos = pixel + vec2<f32>(0.5);
    var b: vec3<f32>;
    var d: vec3<f32>;
    var e: vec3<f32>;
    var f: vec3<f32>;
    var h: vec3<f32>;

    if (upscaling) {
        // EASU output at the centre and four direct neighbours for RCAS.
        e = fsr_easu_srgb(pos, inputSize, outputSize);
        if (amount > 0.0) {
            b = fsr_easu_srgb(pos + vec2<f32>(0.0, -1.0), inputSize, outputSize);
            d = fsr_easu_srgb(pos + vec2<f32>(-1.0, 0.0), inputSize, outputSize);
            f = fsr_easu_srgb(pos + vec2<f32>(1.0, 0.0), inputSize, outputSize);
            h = fsr_easu_srgb(pos + vec2<f32>(0.0, 1.0), inputSize, outputSize);
        } else {
            b = e;
            d = e;
            f = e;
            h = e;
        }
    } else {
        // Native resolution: EASU is the identity, so read the source texels
        // directly at their centres. RCAS sharpens this clean image.
        e = source_tap(pixel, inputSize);
        b = source_tap(pixel + vec2<f32>(0.0, -1.0), inputSize);
        d = source_tap(pixel + vec2<f32>(-1.0, 0.0), inputSize);
        f = source_tap(pixel + vec2<f32>(1.0, 0.0), inputSize);
        h = source_tap(pixel + vec2<f32>(0.0, 1.0), inputSize);
    }

    var color = e;
    if (amount > 0.0) {
        let bL = b.b * 0.5 + (b.r * 0.5 + b.g);
        let dL = d.b * 0.5 + (d.r * 0.5 + d.g);
        let eL = e.b * 0.5 + (e.r * 0.5 + e.g);
        let fL = f.b * 0.5 + (f.r * 0.5 + f.g);
        let hL = h.b * 0.5 + (h.r * 0.5 + h.g);

        var nz = 0.25 * bL + 0.25 * dL + 0.25 * fL + 0.25 * hL - eL;
        nz = saturate(abs(nz) / max(max3f(max3f(bL, dL, eL), fL, hL) - min3f(min3f(bL, dL, eL), fL, hL), 1e-6));
        nz = -0.5 * nz + 1.0;

        let mn4R = min(min3f(b.r, d.r, f.r), h.r);
        let mn4G = min(min3f(b.g, d.g, f.g), h.g);
        let mn4B = min(min3f(b.b, d.b, f.b), h.b);
        let mx4R = max(max3f(b.r, d.r, f.r), h.r);
        let mx4G = max(max3f(b.g, d.g, f.g), h.g);
        let mx4B = max(max3f(b.b, d.b, f.b), h.b);

        let peakC = vec2<f32>(1.0, -4.0);
        let hitMinR = min(mn4R, e.r) / max(4.0 * mx4R, 1e-6);
        let hitMinG = min(mn4G, e.g) / max(4.0 * mx4G, 1e-6);
        let hitMinB = min(mn4B, e.b) / max(4.0 * mx4B, 1e-6);
        let hitMaxR = (peakC.x - max(mx4R, e.r)) / max(4.0 * mn4R + peakC.y, 1e-6);
        let hitMaxG = (peakC.x - max(mx4G, e.g)) / max(4.0 * mn4G + peakC.y, 1e-6);
        let hitMaxB = (peakC.x - max(mx4B, e.b)) / max(4.0 * mn4B + peakC.y, 1e-6);
        let lobeR = max(-hitMinR, hitMaxR);
        let lobeG = max(-hitMinG, hitMaxG);
        let lobeB = max(-hitMinB, hitMaxB);
        const FSR_RCAS_LIMIT: f32 = 0.25 - (1.0 / 16.0);
        // RCAS lobe scale: the setting amount is con.x (0..1), so 1.0 is the
        // full AMD RCAS strength and lower values reduce halos smoothly.
        var lobe = max(-FSR_RCAS_LIMIT, min(max3f(lobeR, lobeG, lobeB), 0.0)) * amount;
        lobe = lobe * nz;
        let rcpL = 1.0 / (4.0 * lobe + 1.0);
        color = vec3<f32>(
            (lobe * b.r + lobe * d.r + lobe * h.r + lobe * f.r + e.r) * rcpL,
            (lobe * b.g + lobe * d.g + lobe * h.g + lobe * f.g + e.g) * rcpL,
            (lobe * b.b + lobe * d.b + lobe * h.b + lobe * f.b + e.b) * rcpL,
        );
    }

    color = to_linear3(color);
    return vec4<f32>(color, 1.0);
}
