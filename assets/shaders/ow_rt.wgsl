// Open World ray-traced reflection and refraction pass (compute shader).
//
// One thread per atlas texel. The atlas is a grid of square tiles that
// together cover the whole camera view; tile (tx, ty) holds the pixels of the
// screen rectangle [tx/T, (tx+1)/T] x [ty/T, (ty+1)/T]. For each pixel a
// primary ray is built from the camera's inverse clip-from-world matrix. If
// the ray meets a water or glass receiver plane before any scene geometry,
// the shader traces a reflection ray and a refraction ray into the BVH of the
// spawned chunk geometry.
//
// Reflection atlas: rgb = reflected radiance, a = 1 when the pixel was traced.
// Refraction atlas: rgb = radiance seen through the surface, a = depth / 32 m.
// All radiance is scene-referred linear light in the same units as the sky
// dome shader (before exposure and tone mapping).

struct Params {
    inv_clip: mat4x4<f32>,
    // xyz = direction to the sun, w = ambient light scale
    sun_dir: vec4<f32>,
    // rgb = sun radiance (pre-exposure), w = eye exposure flag (unused)
    sun_colour: vec4<f32>,
    zenith: vec4<f32>,
    horizon: vec4<f32>,
    ground: vec4<f32>,
    // tiles_x, tiles_y, tile_px, atlas_px
    grid: vec4<f32>,
    // receiver_count, viewport_w, viewport_h, active_tiles
    misc: vec4<f32>,
};

@group(0) @binding(0) var<uniform> P: Params;
// Two vec4 per node: (min.xyz, a), (max.xyz, b). Leaf: a = first tri,
// b = -count. Inner node: a = left child, b = right child.
@group(0) @binding(1) var<storage, read> nodes: array<vec4<f32>>;
// Three vec4 per triangle: (ax,ay,az,bx), (by,bz,cx,cy), (cz,r,g,b).
@group(0) @binding(2) var<storage, read> tris: array<vec4<f32>>;
// Four vec4 per receiver: (centre, kind), (u_axis, half_u), (v_axis,
// half_v), (normal, 0). kind 0 = water, 1 = glass.
@group(0) @binding(3) var<storage, read> receivers: array<vec4<f32>>;
// One float per atlas tile: 1 = tile touches a receiver, 0 = skip.
@group(0) @binding(4) var<storage, read> tiles: array<f32>;
@group(0) @binding(5) var refl_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var refr_out: texture_storage_2d<rgba16float, write>;

struct Hit {
    t: f32,
    n: vec3<f32>,
    albedo: vec3<f32>,
};

fn sky(d: vec3<f32>) -> vec3<f32> {
    let up = d.y;
    let t = pow(clamp(up, 0.0, 1.0), 0.42);
    var col = mix(P.horizon.rgb, P.zenith.rgb, t);
    let sd = max(dot(normalize(d), normalize(P.sun_dir.xyz)), 0.0);
    col += P.sun_colour.rgb * (pow(sd, 240.0) * 1.6 + pow(sd, 16.0) * 0.22 + pow(sd, 5.0) * 0.05);
    let below = clamp(-up / 0.05, 0.0, 1.0);
    return mix(col, P.ground.rgb, below);
}

fn tri_hit(o: vec3<f32>, d: vec3<f32>, i: u32) -> Hit {
    let k = i * 3u;
    let v0 = tris[k];
    let v1 = tris[k + 1u];
    let v2 = tris[k + 2u];
    let a = vec3<f32>(v0.x, v0.y, v0.z);
    let b = vec3<f32>(v0.w, v1.x, v1.y);
    let c = vec3<f32>(v1.z, v1.w, v2.x);
    let e1 = b - a;
    let e2 = c - a;
    let pv = cross(d, e2);
    let det = dot(e1, pv);
    var out: Hit;
    out.t = -1.0;
    if (abs(det) < 1e-8) {
        return out;
    }
    let inv = 1.0 / det;
    let tv = o - a;
    let u = dot(tv, pv) * inv;
    if (u < 0.0 || u > 1.0) {
        return out;
    }
    let qv = cross(tv, e1);
    let v = dot(d, qv) * inv;
    if (v < 0.0 || u + v > 1.0) {
        return out;
    }
    let t = dot(e2, qv) * inv;
    if (t <= 0.01) {
        return out;
    }
    out.t = t;
    out.n = normalize(cross(e1, e2));
    out.albedo = vec3<f32>(v2.y, v2.z, v2.w);
    return out;
}

fn trace_scene(o: vec3<f32>, d: vec3<f32>, tmax_in: f32) -> Hit {
    var best: Hit;
    best.t = tmax_in;
    best.n = vec3<f32>(0.0, 1.0, 0.0);
    best.albedo = vec3<f32>(0.0);
    let node_count = arrayLength(&nodes) / 2u;
    if (node_count == 0u) {
        best.t = -1.0;
        return best;
    }
    var stack: array<u32, 40>;
    var sp: u32 = 0u;
    stack[0] = 0u;
    sp = 1u;
    let inv_d = 1.0 / select(d, vec3<f32>(1e-8), abs(d) < vec3<f32>(1e-8));
    loop {
        if (sp == 0u) {
            break;
        }
        sp -= 1u;
        let ni = stack[sp];
        let n0 = nodes[ni * 2u];
        let n1 = nodes[ni * 2u + 1u];
        let mn = vec3<f32>(n0.x, n0.y, n0.z);
        let mx = vec3<f32>(n1.x, n1.y, n1.z);
        let ta = (mn - o) * inv_d;
        let tb = (mx - o) * inv_d;
        let t0 = min(ta, tb);
        let t1 = max(ta, tb);
        let tn = max(max(t0.x, t0.y), max(t0.z, 0.0));
        let tf = min(min(t1.x, t1.y), t1.z);
        if (tn > tf || tn > best.t) {
            continue;
        }
        let b = n1.w;
        if (b < 0.0) {
            let first = u32(n0.w + 0.5);
            let count = u32(-b + 0.5);
            for (var k = 0u; k < count; k++) {
                let h = tri_hit(o, d, first + k);
                if (h.t > 0.0 && h.t < best.t) {
                    best = h;
                }
            }
        } else {
            if (sp + 2u <= 40u) {
                stack[sp] = u32(n0.w + 0.5);
                sp += 1u;
                stack[sp] = u32(b + 0.5);
                sp += 1u;
            }
        }
    }
    if (best.t >= tmax_in) {
        best.t = -1.0;
    }
    return best;
}

fn shade(h: Hit) -> vec3<f32> {
    var n = h.n;
    if (dot(n, P.sun_dir.xyz) < 0.0) {
        n = -n;
    }
    let ndl = max(dot(n, normalize(P.sun_dir.xyz)), 0.0);
    let amb = mix(P.horizon.rgb, P.zenith.rgb, 0.5) * P.sun_dir.w * (0.55 + 0.45 * n.y);
    return h.albedo * (P.sun_colour.rgb * ndl * 1.15 + amb);
}

fn radiance(o: vec3<f32>, d: vec3<f32>) -> vec3<f32> {
    let h = trace_scene(o, d, 250.0);
    if (h.t > 0.0) {
        return shade(h);
    }
    return sky(d);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let tiles_x = u32(P.grid.x);
    let tile_px = u32(P.grid.z);
    let atlas_px = u32(P.grid.w);
    let ax = gid.x;
    let ay = gid.y;
    if (ax >= atlas_px || ay >= atlas_px) {
        return;
    }
    let tile_x = ax / tile_px;
    let tile_y = ay / tile_px;
    let tile = tile_y * tiles_x + tile_x;
    if (tile >= arrayLength(&tiles) || tiles[tile] < 0.5) {
        return;
    }
    // Screen position (0..1, y down) for this atlas texel.
    let lx = f32(ax % tile_px) + 0.5;
    let ly = f32(ay % tile_px) + 0.5;
    let screen = (vec2<f32>(f32(tile_x * tile_px), f32(tile_y * tile_px)) + vec2<f32>(lx, ly)) / f32(atlas_px);
    let ndc = vec2<f32>(screen.x * 2.0 - 1.0, 1.0 - screen.y * 2.0);
    var pn = P.inv_clip * vec4<f32>(ndc, 1.0, 1.0);
    pn = pn / pn.w;
    var pf = P.inv_clip * vec4<f32>(ndc, 0.0, 1.0);
    pf = pf / pf.w;
    let dir = normalize(pf.xyz - pn.xyz);
    let origin = pn.xyz;

    // Nearest receiver plane along the primary ray.
    let count = u32(P.misc.x);
    var t_recv = 1e30;
    var kind = 0.0;
    var rn = vec3<f32>(0.0, 1.0, 0.0);
    var rp = vec3<f32>(0.0);
    for (var i = 0u; i < count; i++) {
        let r0 = receivers[i * 4u];
        let r3 = receivers[i * 4u + 3u];
        let c = r0.xyz;
        let n = r3.xyz;
        let denom = dot(dir, n);
        if (abs(denom) < 1e-5) {
            continue;
        }
        let t = dot(c - origin, n) / denom;
        if (t < 0.1 || t >= t_recv) {
            continue;
        }
        let p = origin + dir * t;
        let q = p - c;
        let r1 = receivers[i * 4u + 1u];
        let r2 = receivers[i * 4u + 2u];
        if (abs(dot(q, r1.xyz)) <= r1.w && abs(dot(q, r2.xyz)) <= r2.w) {
            t_recv = t;
            kind = r0.w;
            rn = n;
            rp = p;
        }
    }

    var refl = vec3<f32>(0.0);
    var refr = vec3<f32>(0.0);
    var valid = 0.0;
    var depth = 0.0;
    if (kind > 0.0) {
        // The receiver plane must be in front of the first scene hit.
        let prim = trace_scene(origin, dir, t_recv + 0.75);
        if (prim.t < 0.0 || prim.t > t_recv - 0.05) {
            valid = 1.0;
            var n = rn;
            if (kind < 0.5) {
                n = vec3<f32>(0.0, 1.0, 0.0);
            } else if (dot(n, dir) > 0.0) {
                n = -n;
            }
            let rd = reflect(dir, n);
            refl = radiance(rp + n * 0.03, rd);
            var td = refract(dir, n, select(1.0 / 1.5, 1.0 / 1.333, kind < 0.5));
            if (length(td) < 0.5) {
                td = rd;
            }
            td = normalize(td);
            if (kind < 0.5) {
                let tr = trace_scene(rp - n * 0.05, td, 26.0);
                if (tr.t > 0.0) {
                    refr = shade(tr);
                    depth = tr.t;
                } else {
                    refr = P.ground.rgb * 0.6;
                    depth = 26.0;
                }
            } else {
                let tr = trace_scene(rp + td * 0.05, td, 14.0);
                if (tr.t > 0.0) {
                    refr = shade(tr);
                    depth = tr.t;
                } else {
                    refr = P.zenith.rgb * 0.3;
                    depth = 4.0;
                }
            }
        }
    }
    textureStore(refl_out, vec2<i32>(i32(ax), i32(ay)), vec4<f32>(refl, valid));
    textureStore(refr_out, vec2<i32>(i32(ax), i32(ay)), vec4<f32>(refr, clamp(depth / 32.0, 0.0, 1.0)));
}
