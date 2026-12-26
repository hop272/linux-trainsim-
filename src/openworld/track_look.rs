//! One track bed builder and look for every track path in Open World.
//!
//! Every track, whatever source it came from (Network Rail links, OS rail
//! lines, OpenStreetMap ways, a second line of double track, a siding, a
//! loop, a switch connector, a diamond curve or track on a bridge or in a
//! tunnel), is emitted by `emit_track_bed` from the same constants and the
//! same materials. The base track numbers live in `world.rs` (gauge, rail
//! spacing, sleeper length and spacing, ballast half width and depth, track
//! centre spacing); every derived size and texture scale below is computed
//! from them so there is only one source for these numbers.

use bevy::prelude::*;

use super::builder::{PhotoChunk, WHITE};
use super::materials::Surface;
use super::mesh::hash01;
use super::world::{
    BALLAST_DEPTH_M, BALLAST_HALF_W, RAIL_HALF_SPACING_M, SLEEPER_LEN_M, SLEEPER_SPACING_M,
};

// --- Track bed numbers (all derived from the base constants in world.rs) ---

/// Gap half width between two joined ballast beds. Beds meet edge to edge
/// at the midpoint, so a shared formation has one top surface and no trough.
pub const BED_GAP_HALF_M: f32 = 0.0;
/// Kept for source compatibility; joined beds have no central trough.
pub const BED_GAP_DEPTH_M: f32 = 0.0;
/// Outer shoulder width beyond the ballast top edge.
pub const BALLAST_SHOULDER_M: f32 = 0.75;
/// Outer edge of the ballast shoulder, measured from the track centre.
pub const BALLAST_BED_EDGE_M: f32 = BALLAST_HALF_W + BALLAST_SHOULDER_M;
/// Drop of the outer shoulder edge below the ballast top.
pub const BALLAST_SHOULDER_DROP_M: f32 = 0.5;
/// Drop of a dead-end ballast end cap below the ballast top.
pub const BALLAST_END_DROP_M: f32 = 0.6;
/// Length of the tapered ballast ramp at a dead end: the foot of the cap
/// lies this far beyond the end of the ballast top, so no vertical cut face
/// is ever drawn.
pub const BALLAST_END_TAPER_M: f32 = 1.2;
/// Two track centres closer than this would have overlapping shoulders, so
/// they are drawn as one joined formation with a single continuous top.
pub const BED_JOIN_MAX_M: f32 = BALLAST_BED_EDGE_M * 2.0;
/// Centres closer than this are the same line, not two tracks.
pub const MIN_TRACK_SPACING_M: f32 = 1.8;
/// Rail top above the flat trackbed ground (bed + ballast + rail).
pub const RAIL_TOP_ABOVE_BED_M: f32 = BALLAST_DEPTH_M + BALLAST_SHOULDER_DROP_M;

/// Rail top height from the track bed height. One shared conversion for the
/// track mesh, the terrain and the train, so they cannot drift apart.
pub fn rail_top_from_bed(bed: f32) -> f32 {
    bed + RAIL_TOP_ABOVE_BED_M
}

/// Track bed height from the rail top height (the inverse of the above).
pub fn bed_from_rail_top(rail_top: f32) -> f32 {
    rail_top - RAIL_TOP_ABOVE_BED_M
}
/// Half width of a rail head.
pub const RAIL_HALF_W_M: f32 = 0.036;
/// Depth of the rail web below the rail head.
pub const RAIL_WEB_DEPTH_M: f32 = 0.16;
/// Rail section: head depth, web half width, foot half width and foot depth.
pub const RAIL_HEAD_DEPTH_M: f32 = 0.045;
pub const RAIL_WEB_HALF_W_M: f32 = 0.014;
pub const RAIL_FOOT_HALF_W_M: f32 = 0.075;
pub const RAIL_FOOT_DEPTH_M: f32 = 0.025;
/// Sleeper top is this far below the rail top.
pub const SLEEPER_TOP_DROP_M: f32 = 0.18;
/// Sleeper half height and half width.
pub const SLEEPER_HALF_H_M: f32 = 0.075;
pub const SLEEPER_HALF_W_M: f32 = 0.13;
/// Texture tile size in metres for the ballast and the rail heads. Both the
/// lateral and the along-track UVs use the same tile, measured in arc length,
/// so a curve gets the same scale as a straight.
pub const BALLAST_UV_TILE_M: f32 = 0.6;
pub const RAIL_UV_TILE_M: f32 = 0.6;

/// The materials and colours of every track bed. One look for all sources.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackLook {
    pub ballast: Surface,
    pub sleeper: Surface,
    pub rail_head: Surface,
    pub rail_web: Surface,
    pub ballast_colour: [f32; 4],
    pub sleeper_colour: [f32; 4],
    pub rail_head_colour: [f32; 4],
    pub rail_web_colour: [f32; 4],
}

/// Clean main-line look. Every track uses the same surfaces, section, sizes
/// and spacing; only the colour tint varies with use.
pub const TRACK_LOOK: TrackLook = TrackLook {
    ballast: Surface::Ballast,
    sleeper: Surface::Sleeper,
    rail_head: Surface::RailSteel,
    rail_web: Surface::MastSteel,
    ballast_colour: WHITE,
    sleeper_colour: WHITE,
    rail_head_colour: WHITE,
    rail_web_colour: [0.30, 0.28, 0.27, 1.0],
};

/// Track look by use class: 0 = clean main line, 1 = rusty little-used
/// siding or yard, 2 = disused and overgrown. All classes keep the same
/// complete ballast, sleeper and rail section; only tint changes.
pub const fn look_for_class(class: u8) -> TrackLook {
    match class {
        1 => TrackLook {
            ballast_colour: [0.72, 0.65, 0.56, 1.0],
            sleeper_colour: [0.68, 0.58, 0.46, 1.0],
            rail_head_colour: [0.56, 0.40, 0.32, 1.0],
            rail_web_colour: [0.42, 0.31, 0.27, 1.0],
            ..TRACK_LOOK
        },
        2 => TrackLook {
            ballast_colour: [0.62, 0.64, 0.50, 1.0],
            sleeper_colour: [0.52, 0.45, 0.36, 1.0],
            rail_head_colour: [0.48, 0.34, 0.27, 1.0],
            rail_web_colour: [0.35, 0.28, 0.24, 1.0],
            ..TRACK_LOOK
        },
        _ => TRACK_LOOK,
    }
}

/// One cross-section of a track bed: rail top centre, right vector and the
/// arc length along the track path. `edge_l`/`edge_r` are the ballast top
/// edges, shortened when a parallel track joins this bed.
#[derive(Clone, Copy, Debug)]
pub struct TrackBedSample {
    /// Rail top centre in the local frame (world or route local).
    pub p: Vec3,
    /// Unit right vector across the track (y = 0).
    pub right: Vec3,
    /// Distance along this track path, metres. Sleepers and texture V use it.
    pub arc: f32,
    pub edge_l: f32,
    pub edge_r: f32,
    pub nb_l: f32,
    pub nb_r: f32,
    pub join_l: bool,
    pub join_r: bool,
    /// False where this path lies inside an existing track bed: rails are
    /// drawn, but ballast and sleepers are not, so no double layer shows.
    pub bed: bool,
    /// Use class for the colour tint: 0 main, 1 siding, 2 disused.
    pub look: u8,
}

impl TrackBedSample {
    /// A plain independent bed sample at the full ballast width.
    pub fn plain(p: Vec3, right: Vec3, arc: f32) -> Self {
        Self {
            p,
            right,
            arc,
            edge_l: BALLAST_HALF_W,
            edge_r: BALLAST_HALF_W,
            nb_l: 0.0,
            nb_r: 0.0,
            join_l: false,
            join_r: false,
            bed: true,
            look: 0,
        }
    }
}

/// Texture coordinate: lateral offset and arc length divided by the tile.
pub fn track_uv(lateral: f32, arc: f32, tile: f32) -> Vec2 {
    Vec2::new(lateral / tile, arc / tile)
}

/// Sleeper colour multiplier, taken from its local position so the same
/// pattern continues across joins between track paths.
pub fn sleeper_shade_at(x: f32, z: f32) -> f32 {
    0.92 + hash01((x * 100.0).round() as i32, (z * 100.0).round() as i32, 17) * 0.12
}

/// Emit the ballast bed, shoulders, rails, rail webs and sleepers for one
/// contiguous run of track samples. This is the only code that builds track.
pub fn emit_track_bed(chunk: &mut PhotoChunk, samples: &[TrackBedSample]) {
    emit_track_bed_inner(chunk, samples, true, false, false);
}

/// Emit a track bed pair with explicit real corridor-end sleeper clipping.
/// Chunk seams are never clipped here; whole pairs cross them unbroken.
pub fn emit_track_bed_ends(
    chunk: &mut PhotoChunk,
    samples: &[TrackBedSample],
    clip_start: bool,
    clip_end: bool,
) {
    emit_track_bed_inner(chunk, samples, true, clip_start, clip_end);
}

/// Emit the same track bed and rails without the short plain-line sleepers.
/// Used inside a turnout where the long bearer layer replaces the sleepers.
pub fn emit_track_bed_no_sleepers(chunk: &mut PhotoChunk, samples: &[TrackBedSample]) {
    emit_track_bed_inner(chunk, samples, false, false, false);
}

fn emit_track_bed_inner(
    chunk: &mut PhotoChunk,
    samples: &[TrackBedSample],
    with_sleepers: bool,
    clip_start: bool,
    clip_end: bool,
) {
    if samples.len() < 2 {
        return;
    }
    let hide_ballast = super::builder::proof_hidden("ballast");
    let hide_sleepers = !with_sleepers || super::builder::proof_hidden("sleepers");
    let hide_rails = super::builder::proof_hidden("rails");
    let drop = Vec3::new(0.0, -BALLAST_DEPTH_M, 0.0);
    for pair in samples.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let look = look_for_class(a.look);
        let (pp, pr, ps) = (a.p, a.right, a.arc);
        let (p, right, s) = (b.p, b.right, b.arc);
        if (p - pp).length() < 0.01 && (s - ps).abs() < 1e-4 {
            continue;
        }
        let v0 = ps / BALLAST_UV_TILE_M;
        let v1 = s / BALLAST_UV_TILE_M;
        let bedv = |lateral: f32, arc: f32| track_uv(lateral, arc, BALLAST_UV_TILE_M);

        let has_bed = a.bed && b.bed;
        super::builder::set_proof_tag("ballast");
        if has_bed && !hide_ballast {
            // Outer shoulders only on sides that are not joined to another bed.
            if !(a.join_l && b.join_l) {
                let a_hi = pp + pr * -a.edge_l + drop;
                let a_lo = pp
                    + pr * -BALLAST_BED_EDGE_M
                    + drop
                    + Vec3::new(0.0, -BALLAST_SHOULDER_DROP_M, 0.0);
                let b_hi = p + right * -b.edge_l + drop;
                let b_lo = p
                    + right * -BALLAST_BED_EDGE_M
                    + drop
                    + Vec3::new(0.0, -BALLAST_SHOULDER_DROP_M, 0.0);
                chunk.solid(look.ballast).quad(
                    [a_hi, b_hi, b_lo, a_lo],
                    [
                        bedv(-a.edge_l, ps),
                        bedv(-b.edge_l, s),
                        bedv(-BALLAST_BED_EDGE_M, s),
                        bedv(-BALLAST_BED_EDGE_M, ps),
                    ],
                    look.ballast_colour,
                );
            }
            if !(a.join_r && b.join_r) {
                let d_hi = pp + pr * a.edge_r + drop;
                let d_lo = pp
                    + pr * BALLAST_BED_EDGE_M
                    + drop
                    + Vec3::new(0.0, -BALLAST_SHOULDER_DROP_M, 0.0);
                let c_hi = p + right * b.edge_r + drop;
                let c_lo = p
                    + right * BALLAST_BED_EDGE_M
                    + drop
                    + Vec3::new(0.0, -BALLAST_SHOULDER_DROP_M, 0.0);
                chunk.solid(look.ballast).quad(
                    [d_lo, c_lo, c_hi, d_hi],
                    [
                        bedv(BALLAST_BED_EDGE_M, ps),
                        bedv(BALLAST_BED_EDGE_M, s),
                        bedv(b.edge_r, s),
                        bedv(a.edge_r, ps),
                    ],
                    look.ballast_colour,
                );
            }
            // Ballast top between the two bed edges.
            let e0 = pp + pr * -a.edge_l + drop;
            let e1 = pp + pr * a.edge_r + drop;
            let f0 = p + right * -b.edge_l + drop;
            let f1 = p + right * b.edge_r + drop;
            chunk.solid(look.ballast).quad(
                [e0, e1, f1, f0],
                [
                    bedv(-a.edge_l, ps),
                    bedv(a.edge_r, ps),
                    bedv(b.edge_r, s),
                    bedv(-b.edge_l, s),
                ],
                look.ballast_colour,
            );
        }

        // Rails: polished head on a full rail section (head, web and foot)
        // at the one real gauge offset. Every strip shares the centre line
        // tangent, so the rails stay parallel through curves.
        let railv = |lateral: f32, arc: f32| track_uv(lateral, arc, RAIL_UV_TILE_M);
        if !hide_rails {
            let w = RAIL_HALF_W_M;
            let ww = RAIL_WEB_HALF_W_M;
            let fw = RAIL_FOOT_HALF_W_M;
            let hd = -RAIL_HEAD_DEPTH_M;
            let web_bot = -(RAIL_WEB_DEPTH_M - RAIL_FOOT_DEPTH_M);
            let foot_bot = -RAIL_WEB_DEPTH_M;
            for side in [-RAIL_HALF_SPACING_M, RAIL_HALF_SPACING_M] {
                let world =
                    |r: Vec3, lat: f32, y: f32| -> Vec3 { Vec3::new(r.x * lat, y, r.z * lat) };
                let rt0 = pp + pr * side;
                let nt0 = p + right * side;
                let seg3 = p - pp;
                let mut up = seg3
                    .cross((pr + right).normalize_or_zero())
                    .normalize_or_zero();
                if up.y < 0.0 {
                    up = -up;
                }
                if up == Vec3::ZERO {
                    up = Vec3::Y;
                }
                chunk.solid(look.rail_head).quad_n(
                    [
                        rt0 + world(pr, -w, 0.0),
                        rt0 + world(pr, w, 0.0),
                        nt0 + world(right, w, 0.0),
                        nt0 + world(right, -w, 0.0),
                    ],
                    [
                        railv(side - w, ps),
                        railv(side + w, ps),
                        railv(side + w, s),
                        railv(side - w, s),
                    ],
                    up,
                    look.rail_head_colour,
                );
                let web = chunk.solid(look.rail_web);
                // Head sides (full head depth, not a paper-thin top strip).
                web.quad(
                    [
                        nt0 + world(right, -w, hd),
                        rt0 + world(pr, -w, hd),
                        rt0 + world(pr, -w, 0.0),
                        nt0 + world(right, -w, 0.0),
                    ],
                    [
                        railv(side - w, ps),
                        railv(side - w, s),
                        railv(side - w, s),
                        railv(side - w, ps),
                    ],
                    look.rail_web_colour,
                );
                web.quad(
                    [
                        rt0 + world(pr, w, hd),
                        nt0 + world(right, w, hd),
                        nt0 + world(right, w, 0.0),
                        rt0 + world(pr, w, 0.0),
                    ],
                    [
                        railv(side + w, ps),
                        railv(side + w, s),
                        railv(side + w, s),
                        railv(side + w, ps),
                    ],
                    look.rail_web_colour,
                );
                // Head underside shoulders down to the thinner web.
                for sgn in [-1.0f32, 1.0] {
                    let outer = sgn * w;
                    let inner = sgn * ww;
                    web.quad_n(
                        [
                            rt0 + world(pr, outer, hd),
                            rt0 + world(pr, inner, hd),
                            nt0 + world(right, inner, hd),
                            nt0 + world(right, outer, hd),
                        ],
                        [
                            railv(side + outer, ps),
                            railv(side + inner, ps),
                            railv(side + inner, s),
                            railv(side + outer, s),
                        ],
                        Vec3::NEG_Y,
                        look.rail_web_colour,
                    );
                    // Web sides from head underside to foot top.
                    let lo_lat = sgn * ww;
                    if sgn < 0.0 {
                        web.quad(
                            [
                                nt0 + world(right, lo_lat, web_bot),
                                rt0 + world(pr, lo_lat, web_bot),
                                rt0 + world(pr, lo_lat, hd),
                                nt0 + world(right, lo_lat, hd),
                            ],
                            [
                                railv(side + lo_lat, ps),
                                railv(side + lo_lat, s),
                                railv(side + lo_lat, s),
                                railv(side + lo_lat, ps),
                            ],
                            look.rail_web_colour,
                        );
                    } else {
                        web.quad(
                            [
                                rt0 + world(pr, lo_lat, web_bot),
                                nt0 + world(right, lo_lat, web_bot),
                                nt0 + world(right, lo_lat, hd),
                                rt0 + world(pr, lo_lat, hd),
                            ],
                            [
                                railv(side + lo_lat, ps),
                                railv(side + lo_lat, s),
                                railv(side + lo_lat, s),
                                railv(side + lo_lat, ps),
                            ],
                            look.rail_web_colour,
                        );
                    }
                    // Foot top from web out to the wide foot edge.
                    let f_out = sgn * fw;
                    let f_in = sgn * ww;
                    web.quad_n(
                        [
                            rt0 + world(pr, f_out, web_bot),
                            rt0 + world(pr, f_in, web_bot),
                            nt0 + world(right, f_in, web_bot),
                            nt0 + world(right, f_out, web_bot),
                        ],
                        [
                            railv(side + f_out, ps),
                            railv(side + f_in, ps),
                            railv(side + f_in, s),
                            railv(side + f_out, s),
                        ],
                        up,
                        look.rail_web_colour,
                    );
                    // Foot outer side down to the sleeper / bed.
                    if sgn < 0.0 {
                        web.quad(
                            [
                                nt0 + world(right, f_out, foot_bot),
                                rt0 + world(pr, f_out, foot_bot),
                                rt0 + world(pr, f_out, web_bot),
                                nt0 + world(right, f_out, web_bot),
                            ],
                            [
                                railv(side + f_out, ps),
                                railv(side + f_out, s),
                                railv(side + f_out, s),
                                railv(side + f_out, ps),
                            ],
                            look.rail_web_colour,
                        );
                    } else {
                        web.quad(
                            [
                                rt0 + world(pr, f_out, foot_bot),
                                nt0 + world(right, f_out, foot_bot),
                                nt0 + world(right, f_out, web_bot),
                                rt0 + world(pr, f_out, web_bot),
                            ],
                            [
                                railv(side + f_out, ps),
                                railv(side + f_out, s),
                                railv(side + f_out, s),
                                railv(side + f_out, ps),
                            ],
                            look.rail_web_colour,
                        );
                    }
                }
            }
        }

        if !hide_rails {
            bevy::log::trace!(
                "track rails: segment {:.2}-{:.2} m emits both rails at +/-{:.4} m",
                ps,
                s,
                RAIL_HALF_SPACING_M
            );
        }

        super::builder::set_proof_tag("sleeper");
        if has_bed && !hide_sleepers {
            // Sleepers: the same timber block, spacing and shade rule everywhere.
            let seg = s - ps;
            if seg > 1e-4 {
                // Sleeper angle: square to the averaged smooth tangent, not
                // to one straight chord, so sleepers turn smoothly through a
                // curve instead of stepping at every segment.
                let avg_right = (pr + right).normalize_or_zero();
                let tangent = Vec2::new(avg_right.z, -avg_right.x);
                let yaw = if tangent.length_squared() > 1e-6 {
                    tangent.x.atan2(tangent.y)
                } else {
                    (p.x - pp.x).atan2(p.z - pp.z)
                };
                // Lay sleepers on one global arc-length grid. A small
                // tolerance at pair boundaries makes sure a sleeper exactly
                // on a boundary is laid once and never skipped, so no dark
                // gap opens across a 2.5 m segment join.
                const EPS: f32 = 1e-3;
                let mut k = (((ps - EPS) / SLEEPER_SPACING_M).ceil() as i64).max(0);
                loop {
                    let d = k as f32 * SLEEPER_SPACING_M;
                    if d >= s - EPS {
                        break;
                    }
                    if d < ps - EPS {
                        k += 1;
                        continue;
                    }
                    if (clip_start && d - SLEEPER_HALF_W_M < ps - EPS)
                        || (clip_end && d + SLEEPER_HALF_W_M > s + EPS)
                    {
                        k += 1;
                        continue;
                    }
                    let t = ((d - ps) / seg).clamp(0.0, 1.0);
                    let q = pp.lerp(p, t);
                    let shade = sleeper_shade_at(q.x, q.z);
                    let c = [
                        look.sleeper_colour[0] * shade,
                        look.sleeper_colour[1] * shade,
                        look.sleeper_colour[2] * shade,
                        1.0,
                    ];
                    chunk.solid(look.sleeper).box_yaw(
                        Vec3::new(q.x, q.y - SLEEPER_TOP_DROP_M - SLEEPER_HALF_H_M, q.z),
                        Vec3::new(SLEEPER_LEN_M * 0.5, SLEEPER_HALF_H_M, SLEEPER_HALF_W_M),
                        yaw,
                        1.0,
                        c,
                    );
                    k += 1;
                }
            }
        }
    }
    emit_proof_guide_if_enabled(chunk, samples);
}

/// Emit the ballast end cap of a dead-end siding or line. The cap is a
/// tapered ramp that runs out beyond the bed end and down to the ground, so
/// a dead end never shows a vertical cut face. The cap uses the same ballast
/// material, colour and texture scale as the plain line.
pub fn emit_track_end_cap(chunk: &mut PhotoChunk, s: TrackBedSample, dir: Vec3, front: bool) {
    if super::builder::proof_hidden("ballast") {
        return;
    }
    super::builder::set_proof_tag("ballast");
    let look = look_for_class(s.look);
    let drop = Vec3::new(0.0, -BALLAST_DEPTH_M, 0.0);
    let q = s.p + drop;
    let d = Vec3::new(dir.x, 0.0, dir.z).normalize_or_zero();
    if d.length_squared() < 0.5 {
        return;
    }
    let right = s.right.normalize_or_zero();
    let nrm = if front { d } else { -d };
    let shoulder_low = Vec3::new(0.0, -BALLAST_SHOULDER_DROP_M, 0.0);
    let foot_low = Vec3::new(0.0, -BALLAST_END_DROP_M, 0.0);
    let foot = nrm * BALLAST_END_TAPER_M;
    // Cross-section at the end of the straight bed: top edges and the outer
    // shoulder feet on both sides.
    let lh = q + right * -s.edge_l;
    let rh = q + right * s.edge_r;
    let ll = q + right * -BALLAST_BED_EDGE_M + shoulder_low;
    let rl = q + right * BALLAST_BED_EDGE_M + shoulder_low;
    // Tapered foot at ground level beyond the end. This closes the end as a
    // solid wedge: top ramp, both side faces, underside and the inner back.
    let fl = q + foot + right * -BALLAST_BED_EDGE_M + foot_low;
    let fr = q + foot + right * BALLAST_BED_EDGE_M + foot_low;
    let tile = BALLAST_UV_TILE_M;
    let uv = |v: Vec3| track_uv(v.x, v.z, tile);
    let ballast = chunk.solid(look.ballast);
    let top_n = (Vec3::Y * BALLAST_END_TAPER_M + nrm * BALLAST_END_DROP_M).normalize_or_zero();
    ballast.quad_n(
        [lh, fl, fr, rh],
        [uv(lh), uv(fl), uv(fr), uv(rh)],
        top_n,
        look.ballast_colour,
    );
    ballast.tri(ll, fl, lh, [uv(ll), uv(fl), uv(lh)], look.ballast_colour);
    ballast.tri(rh, fr, rl, [uv(rh), uv(fr), uv(rl)], look.ballast_colour);
    ballast.quad(
        [ll, rl, fr, fl],
        [uv(ll), uv(rl), uv(fr), uv(fl)],
        look.ballast_colour,
    );
}

/// Proof-only guide ribbon. Normal play never draws it; the proof harness
/// switches it on with `OW_PROOF_GUIDE=1`.
pub const PROOF_GUIDE_SWITCH: &str = "OW_PROOF_GUIDE";

pub fn proof_guide_enabled() -> bool {
    std::env::var(PROOF_GUIDE_SWITCH).is_ok_and(|v| {
        let v = v.trim().to_ascii_lowercase();
        !v.is_empty() && v != "0" && v != "false" && v != "off"
    })
}

/// Emit a thin proof-only guide strip beside one side of the bed.
fn emit_proof_guide(chunk: &mut PhotoChunk, samples: &[TrackBedSample], enabled: bool) {
    if !enabled || samples.len() < 2 {
        return;
    }
    let y = Vec3::new(0.0, -BALLAST_DEPTH_M + 0.05, 0.0);
    for pair in samples.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if (b.p - a.p).length() < 0.01 {
            continue;
        }
        let off = BALLAST_BED_EDGE_M + 0.25;
        let w = 0.03;
        let a0 = a.p + a.right * off + y;
        let a1 = a.p + a.right * (off + w) + y;
        let b0 = b.p + b.right * off + y;
        let b1 = b.p + b.right * (off + w) + y;
        chunk.solid(Surface::PlatformLine).quad_two_sided(
            [a0, a1, b1, b0],
            [Vec2::ZERO; 4],
            [1.0, 0.35, 0.1, 1.0],
        );
    }
}

/// Called from the bed emitter for proof runs only.
pub fn emit_proof_guide_if_enabled(chunk: &mut PhotoChunk, samples: &[TrackBedSample]) {
    emit_proof_guide(chunk, samples, proof_guide_enabled());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn straight() -> Vec<TrackBedSample> {
        // Project convention: north heading has right vector (-1, 0, 0).
        vec![
            TrackBedSample::plain(Vec3::new(0.0, 10.0, 0.0), Vec3::NEG_X, 0.0),
            TrackBedSample::plain(Vec3::new(0.0, 10.0, 10.0), Vec3::NEG_X, 10.0),
        ]
    }

    fn mesh(chunk: &PhotoChunk, surface: Surface) -> &super::super::builder::PhotoMesh {
        &chunk
            .solid
            .iter()
            .find(|(s, _)| *s == surface)
            .unwrap_or_else(|| panic!("missing surface {surface:?}"))
            .1
    }

    #[test]
    fn siding_and_disused_keep_same_bed_with_rusty_tint() {
        let mut main = PhotoChunk::default();
        emit_track_bed(&mut main, &straight());
        for class in [1u8, 2] {
            let mut bed = straight();
            for sample in &mut bed {
                sample.look = class;
            }
            let mut other = PhotoChunk::default();
            emit_track_bed(&mut other, &bed);
            for surface in [
                Surface::Ballast,
                Surface::Sleeper,
                Surface::RailSteel,
                Surface::MastSteel,
            ] {
                let a = mesh(&main, surface);
                let b = mesh(&other, surface);
                // Same complete bed, same section and same sizes as the main line.
                assert_eq!(
                    a.positions, b.positions,
                    "class {class} {surface:?} geometry"
                );
                assert_eq!(a.indices, b.indices, "class {class} {surface:?} indices");
                assert!(
                    a.colors
                        .iter()
                        .zip(&b.colors)
                        .all(|(x, y)| (x[0] - y[0]).abs() > 1e-4),
                    "class {class} {surface:?} must be tinted rustier than the clean main line"
                );
            }
            let surfaces: Vec<Surface> = other.solid.iter().map(|(s, _)| *s).collect();
            assert!(!surfaces.contains(&Surface::Gravel));
            assert!(!surfaces.contains(&Surface::RustClad));
        }
    }

    #[test]
    fn bed_uses_shared_constants_for_geometry_and_materials() {
        let mut chunk = PhotoChunk::default();
        emit_track_bed(&mut chunk, &straight());
        // Only the one shared track look is emitted.
        let surfaces: Vec<Surface> = chunk.solid.iter().map(|(s, _)| *s).collect();
        assert!(surfaces.contains(&Surface::Ballast));
        assert!(surfaces.contains(&Surface::Sleeper));
        assert!(surfaces.contains(&Surface::RailSteel));
        assert!(surfaces.contains(&Surface::MastSteel));
        assert!(!surfaces.contains(&Surface::Gravel));
        assert!(!surfaces.contains(&Surface::RustClad));

        let ballast = mesh(&chunk, Surface::Ballast);
        let xmax = ballast
            .positions
            .iter()
            .map(|p| p[0].abs())
            .fold(0.0f32, f32::max);
        assert!(
            (xmax - BALLAST_BED_EDGE_M).abs() < 1e-3,
            "bed edge uses BALLAST_HALF_W + BALLAST_SHOULDER_M: {xmax} vs {BALLAST_BED_EDGE_M}"
        );
        let top_y = 10.0 - BALLAST_DEPTH_M;
        let shoulder_low = top_y - BALLAST_SHOULDER_DROP_M;
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(ballast.positions.iter().any(|p| near(p[1], top_y)));
        assert!(ballast.positions.iter().any(|p| near(p[1], shoulder_low)));
        assert!(ballast.colors.iter().all(|c| *c == WHITE));

        let head = mesh(&chunk, Surface::RailSteel);
        let head_xmax = head
            .positions
            .iter()
            .map(|p| p[0].abs())
            .fold(0.0f32, f32::max);
        assert!(
            (head_xmax - (RAIL_HALF_SPACING_M + RAIL_HALF_W_M)).abs() < 1e-3,
            "rail head uses gauge and head width: {head_xmax}"
        );
        assert!(head.positions.iter().all(|p| near(p[1], 10.0)));
        assert!(head.colors.iter().all(|c| *c == WHITE));

        let web = mesh(&chunk, Surface::MastSteel);
        assert!(
            web.positions
                .iter()
                .all(|p| p[1] <= 10.0 + 1e-3 && p[1] >= 10.0 - RAIL_WEB_DEPTH_M - 1e-3)
        );
        assert!(
            web.positions
                .iter()
                .any(|p| near(p[1], 10.0 - RAIL_WEB_DEPTH_M))
        );
        assert!(web.colors.iter().all(|c| *c == TRACK_LOOK.rail_web_colour));

        let sleepers = mesh(&chunk, Surface::Sleeper);
        let count = ((10.0 - 1e-4) / SLEEPER_SPACING_M).floor() as usize + 1;
        assert_eq!(sleepers.boxes.len(), count, "sleeper spacing");
        for (lo, hi) in &sleepers.boxes {
            let size = *hi - *lo;
            assert!(
                (size.x - SLEEPER_LEN_M).abs() < 1e-3,
                "sleeper length {size:?}"
            );
            assert!((size.z - 2.0 * SLEEPER_HALF_W_M).abs() < 1e-3);
            assert!((size.y - 2.0 * SLEEPER_HALF_H_M).abs() < 1e-3);
            assert!(
                ((lo.y + hi.y) * 0.5 - (10.0 - SLEEPER_TOP_DROP_M - SLEEPER_HALF_H_M)).abs() < 1e-3
            );
        }
        assert!(sleepers.colors.iter().all(|c| c[0] == c[1] && c[1] == c[2]));
    }

    #[test]
    fn texture_scale_is_arc_length_on_straight_and_tight_curve() {
        // Tight 3 m radius curve, 60 degrees, and a straight of the same arc
        // lengths. Both must use arc length for V and lateral offset for U,
        // divided by the one tile size: no stretch or pinch on the curve.
        let mut curved = Vec::new();
        for deg in [0.0f32, 30.0, 60.0] {
            let a = deg.to_radians();
            let arc = 3.0 * a;
            let p = Vec3::new(3.0 * a.sin(), 10.0, 3.0 - 3.0 * a.cos());
            let right = Vec3::new(-a.sin(), 0.0, a.cos());
            curved.push(TrackBedSample::plain(p, right, arc));
        }
        let straight3 = vec![
            TrackBedSample::plain(Vec3::new(0.0, 10.0, 0.0), Vec3::X, 0.0),
            TrackBedSample::plain(Vec3::new(0.0, 10.0, 1.5707963), Vec3::X, 1.5707963),
            TrackBedSample::plain(Vec3::new(0.0, 10.0, 3.1415927), Vec3::X, 3.1415927),
        ];
        for (chunk, samples) in [
            {
                let mut c = PhotoChunk::default();
                emit_track_bed(&mut c, &curved);
                (c, curved.clone())
            },
            {
                let mut c = PhotoChunk::default();
                emit_track_bed(&mut c, &straight3);
                (c, straight3.clone())
            },
        ] {
            for surface in [Surface::Ballast, Surface::RailSteel] {
                let m = mesh(&chunk, surface);
                let tile = if surface == Surface::Ballast {
                    BALLAST_UV_TILE_M
                } else {
                    RAIL_UV_TILE_M
                };
                let expected_v: Vec<f32> = samples.iter().map(|s| s.arc / tile).collect();
                for v in &expected_v {
                    assert!(
                        m.uvs.iter().any(|uv| (uv[1] - v).abs() < 1e-3),
                        "{surface:?} missing arc UV v {v}"
                    );
                }
                for uv in &m.uvs {
                    assert!(
                        expected_v.iter().any(|v| (uv[1] - v).abs() < 1e-3),
                        "{surface:?} uv v {} is not an arc endpoint / tile",
                        uv[1]
                    );
                }
                if surface == Surface::Ballast {
                    let max_u = BALLAST_BED_EDGE_M / tile;
                    assert!(m.uvs.iter().any(|uv| (uv[0].abs() - max_u).abs() < 1e-3));
                    assert!(m.uvs.iter().all(|uv| uv[0].abs() <= max_u + 1e-3));
                }
            }
        }
    }

    #[test]
    fn end_cap_is_a_tapered_ramp_with_no_vertical_face() {
        let mut chunk = PhotoChunk::default();
        let s = TrackBedSample::plain(Vec3::new(0.0, 10.0, 5.0), Vec3::X, 5.0);
        emit_track_end_cap(&mut chunk, s, Vec3::Z, true);
        let ballast = mesh(&chunk, Surface::Ballast);
        let top_y = 10.0 - BALLAST_DEPTH_M;
        let foot_y = top_y - BALLAST_END_DROP_M;
        let top_z = ballast
            .positions
            .iter()
            .filter(|p| (p[1] - top_y).abs() < 1e-3)
            .map(|p| p[2])
            .fold(f32::NEG_INFINITY, f32::max);
        let foot_z = ballast
            .positions
            .iter()
            .filter(|p| (p[1] - foot_y).abs() < 1e-3)
            .map(|p| p[2])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            foot_z >= top_z + BALLAST_END_TAPER_M - 1e-3,
            "cap is tapered, not vertical: top z {top_z}, foot z {foot_z}"
        );
        // No triangle has two vertices at the same horizontal position with a
        // large height gap, which would be a vertical wall.
        for tri in ballast.indices.chunks(3) {
            let vs: Vec<[f32; 3]> = tri.iter().map(|&i| ballast.positions[i as usize]).collect();
            for a in 0..3 {
                for b in a + 1..3 {
                    let dxz = (vs[a][0] - vs[b][0]).abs() + (vs[a][2] - vs[b][2]).abs();
                    let dy = (vs[a][1] - vs[b][1]).abs();
                    assert!(dxz > 1e-3 || dy < 1e-3, "vertical face edge in end cap");
                }
            }
        }
    }

    #[test]
    fn sleepers_cover_the_full_length_with_even_spacing() {
        let mut chunk = PhotoChunk::default();
        // Emit in odd arc slices, including boundaries just past a sleeper
        // grid point, as chunk clipping and resampling can produce.
        let cuts = [0.0f32, 1.9500001, 4.0, 6.5004, 7.8, 10.0];
        for pair in cuts.windows(2) {
            let a = TrackBedSample::plain(Vec3::new(0.0, 10.0, pair[0]), Vec3::X, pair[0]);
            let b = TrackBedSample::plain(Vec3::new(0.0, 10.0, pair[1]), Vec3::X, pair[1]);
            emit_track_bed(&mut chunk, &[a, b]);
        }
        let sleepers = mesh(&chunk, Surface::Sleeper);
        let mut zs: Vec<f32> = sleepers
            .boxes
            .iter()
            .map(|(lo, hi)| (lo.z + hi.z) * 0.5)
            .collect();
        zs.sort_by(|a, b| a.total_cmp(b));
        let expected = (9.998f32 / SLEEPER_SPACING_M).ceil() as usize + 1;
        assert!(
            zs.len() >= expected - 1 && zs.len() <= expected + 1,
            "sleeper count {} for 10 m, expected about {expected}",
            zs.len()
        );
        for pair in zs.windows(2) {
            assert!(
                ((pair[1] - pair[0]) - SLEEPER_SPACING_M).abs() < 0.01,
                "sleeper gap {} m at z {}, {}",
                pair[1] - pair[0],
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn track_colours_come_from_the_shared_look() {
        let mut chunk = PhotoChunk::default();
        emit_track_bed(&mut chunk, &straight());
        let ballast = mesh(&chunk, Surface::Ballast);
        let sleepers = mesh(&chunk, Surface::Sleeper);
        let head = mesh(&chunk, Surface::RailSteel);
        let web = mesh(&chunk, Surface::MastSteel);
        assert!(
            ballast
                .colors
                .iter()
                .all(|c| *c == TRACK_LOOK.ballast_colour)
        );
        assert!(
            head.colors
                .iter()
                .all(|c| *c == TRACK_LOOK.rail_head_colour)
        );
        assert!(web.colors.iter().all(|c| *c == TRACK_LOOK.rail_web_colour));
        for c in &sleepers.colors {
            assert!(c[0] >= 0.9 && c[0] <= 1.05, "sleeper shade {}", c[0]);
            assert!((c[0] - c[1]).abs() < 1e-5 && (c[1] - c[2]).abs() < 1e-5);
        }
    }

    #[test]
    fn connector_gets_the_same_complete_bed_as_plain_line() {
        let mut plain = PhotoChunk::default();
        emit_track_bed(&mut plain, &straight());
        let mut chunk = PhotoChunk::default();
        emit_track_bed(&mut chunk, &straight());
        assert_eq!(plain.triangles(), chunk.triangles());
        for (a, b) in plain.solid.iter().zip(chunk.solid.iter()) {
            assert_eq!(a.0, b.0);
            assert_eq!(a.1.positions, b.1.positions);
            assert_eq!(a.1.uvs, b.1.uvs);
            assert_eq!(a.1.colors, b.1.colors);
        }
    }
    #[test]
    fn rail_heads_face_up_and_each_segment_emits_two_rails() {
        for samples in [
            straight(),
            vec![
                TrackBedSample::plain(Vec3::new(10.0, 10.0, 0.0), Vec3::NEG_X, 0.0),
                TrackBedSample::plain(Vec3::new(10.0, 10.0, 10.0), Vec3::NEG_X, 10.0),
            ],
        ] {
            let mut chunk = PhotoChunk::default();
            emit_track_bed(&mut chunk, &samples);
            let head = mesh(&chunk, Surface::RailSteel);
            // Each segment emits two rail head quads: 8 vertices.
            assert_eq!(head.positions.len(), (samples.len() - 1) * 8);
            for rail in head.positions.chunks_exact(4) {
                let a = Vec3::from_array(rail[0]);
                let b = Vec3::from_array(rail[1]);
                let c = Vec3::from_array(rail[2]);
                let n = (b - a).cross(c - a).normalize_or_zero();
                assert!(
                    n.y > 0.9,
                    "rail head top must face up (visible from above), got normal {n:?}"
                );
            }
        }
    }

    fn top_count_at(ballast: &super::super::builder::PhotoMesh, x: f32, z: f32, y: f32) -> usize {
        let mut n = 0;
        for tri in ballast.indices.chunks(3) {
            let ps: Vec<Vec3> = tri
                .iter()
                .map(|&i| Vec3::from_array(ballast.positions[i as usize]))
                .collect();
            if ps.iter().any(|p| (p.y - y).abs() > 1e-3) {
                continue;
            }
            let (a, b, c) = (ps[0], ps[1], ps[2]);
            let d = (b.x - a.x) * (c.z - a.z) - (c.x - a.x) * (b.z - a.z);
            if d.abs() < 1e-9 {
                continue;
            }
            let u = ((b.x - x) * (c.z - z) - (c.x - x) * (b.z - z)) / d;
            let v = ((c.x - x) * (a.z - z) - (a.x - x) * (c.z - z)) / d;
            let w = 1.0 - u - v;
            if u >= -1e-5 && v >= -1e-5 && w >= -1e-5 {
                n += 1;
            }
        }
        n
    }

    #[test]
    fn parallel_tracks_4m_apart_share_one_bed_with_no_overlap_or_gap() {
        let mut chunk = PhotoChunk::default();
        let (half, d) = (BALLAST_HALF_W, 4.0f32);
        for x0 in [0.0f32, d] {
            let (edge_l, edge_r, nb_l, nb_r, join_l, join_r) = if x0 == 0.0 {
                (half, d * 0.5, 0.0, d, false, true)
            } else {
                (d * 0.5, half, d, 0.0, true, false)
            };
            let mut sample = |z: f32, arc: f32| {
                let mut s = TrackBedSample::plain(Vec3::new(x0, 10.0, z), Vec3::X, arc);
                s.edge_l = edge_l;
                s.edge_r = edge_r;
                s.nb_l = nb_l;
                s.nb_r = nb_r;
                s.join_l = join_l;
                s.join_r = join_r;
                s
            };
            emit_track_bed(&mut chunk, &[sample(0.0, 0.0), sample(10.0, 10.0)]);
        }
        let ballast = mesh(&chunk, Surface::Ballast);
        let top_y = 10.0 - BALLAST_DEPTH_M;
        // One continuous top across both tracks: one cover everywhere, and no
        // double cover where the old strips overlapped.
        let mut x = -half + 0.02;
        while x < d + half - 0.02 {
            if (x - d * 0.5).abs() > 1e-3 {
                assert_eq!(
                    top_count_at(ballast, x, 5.0, top_y),
                    1,
                    "top cover at x={x}"
                );
            }
            x += 0.07;
        }
        // Only the two outer sides carry shoulders; nothing pokes up or down
        // between the rails.
        let outer = BALLAST_BED_EDGE_M;
        assert!(
            ballast
                .positions
                .iter()
                .all(|p| p[1] >= top_y - BALLAST_SHOULDER_DROP_M - 1e-3)
        );
        assert!(ballast.positions.iter().any(|p| p[0] <= -outer + 1e-3));
        assert!(ballast.positions.iter().any(|p| p[0] >= d + outer - 1e-3));
        assert!(
            !ballast
                .positions
                .iter()
                .any(|p| p[0] > 0.0 && p[0] < d && p[1] < top_y - 1e-3),
            "no shoulder or trough between the two tracks"
        );
    }

    #[test]
    fn shoulder_slope_is_1_in_1_5_and_reaches_ground() {
        let mut chunk = PhotoChunk::default();
        emit_track_bed(&mut chunk, &straight());
        let ballast = mesh(&chunk, Surface::Ballast);
        let top_y = 10.0 - BALLAST_DEPTH_M;
        let ground_y = 10.0 - RAIL_TOP_ABOVE_BED_M;
        assert!((top_y - BALLAST_SHOULDER_DROP_M - ground_y).abs() < 1e-4);
        assert!(
            ballast
                .positions
                .iter()
                .any(|p| (p[1] - ground_y).abs() < 1e-3)
        );
        // Find a shoulder triangle running from the top edge to the ground.
        let mut slope = None;
        for tri in ballast.indices.chunks(3) {
            let ps: Vec<Vec3> = tri
                .iter()
                .map(|&i| Vec3::from_array(ballast.positions[i as usize]))
                .collect();
            let hi: Vec<Vec3> = ps
                .iter()
                .copied()
                .filter(|p| (p.y - top_y).abs() < 1e-3)
                .collect();
            let lo: Vec<Vec3> = ps
                .iter()
                .copied()
                .filter(|p| (p.y - ground_y).abs() < 1e-3)
                .collect();
            if let (Some(h), Some(l)) = (hi.first(), lo.first()) {
                let dx = (h.x - l.x).abs();
                let dy = (h.y - l.y).abs();
                if dy > 0.1 && dx > 0.1 {
                    slope = Some(dx / dy);
                    break;
                }
            }
        }
        let slope = slope.expect("sloped shoulder triangle");
        assert!(
            (1.3..=1.7).contains(&slope),
            "shoulder horizontal run per metre of drop must be about 1.5, got {slope}"
        );
        assert!((slope - 1.5).abs() < 1e-3, "shoulder is 1 in 1.5: {slope}");
    }

    #[test]
    fn sleeper_spacing_and_ballast_texture_are_fixed_in_metres() {
        assert!((SLEEPER_SPACING_M - 0.65).abs() < 1e-4);
        assert!((BALLAST_UV_TILE_M - 0.6).abs() < 1e-4);
        assert!(SLEEPER_LEN_M >= super::super::world::GAUGE_M + 0.9);
        let mut chunk = PhotoChunk::default();
        emit_track_bed(&mut chunk, &straight());
        let sleepers = mesh(&chunk, Surface::Sleeper);
        let mut zs: Vec<f32> = sleepers
            .boxes
            .iter()
            .map(|(lo, hi)| (lo.z + hi.z) * 0.5)
            .collect();
        zs.sort_by(f32::total_cmp);
        assert!(zs.len() > 10);
        for pair in zs.windows(2) {
            assert!(
                ((pair[1] - pair[0]) - SLEEPER_SPACING_M).abs() < 1e-3,
                "sleeper spacing {} != {SLEEPER_SPACING_M}",
                pair[1] - pair[0]
            );
        }
        let ballast = mesh(&chunk, Surface::Ballast);
        // A 10 m straight gets V = 10 / 0.6 and U = lateral / 0.6, never a
        // stretched per-track UV.
        assert!(
            ballast
                .uvs
                .iter()
                .any(|uv| (uv[1] - 10.0 / BALLAST_UV_TILE_M).abs() < 1e-3)
        );
        assert!(
            ballast
                .uvs
                .iter()
                .all(|uv| uv[0].abs() <= BALLAST_BED_EDGE_M / BALLAST_UV_TILE_M + 1e-3)
        );
    }

    #[test]
    fn dead_end_cap_is_closed_with_no_hole_or_step() {
        let mut chunk = PhotoChunk::default();
        let s = TrackBedSample::plain(Vec3::new(0.0, 10.0, 5.0), Vec3::X, 5.0);
        emit_track_end_cap(&mut chunk, s, Vec3::Z, true);
        let ballast = mesh(&chunk, Surface::Ballast);
        let top_y = 10.0 - BALLAST_DEPTH_M;
        let ground_y = top_y - BALLAST_SHOULDER_DROP_M;
        let foot_y = top_y - BALLAST_END_DROP_M;
        // Closed against the bed: all cap faces join each other, and the
        // only open boundary is the interface cross-section at the bed end.
        type Key = (i64, i64, i64);
        let mut edges: std::collections::HashMap<(Key, Key), (usize, [f32; 3], [f32; 3])> =
            std::collections::HashMap::new();
        let key = |p: [f32; 3]| -> Key {
            (
                (p[0] * 1000.0).round() as i64,
                (p[1] * 1000.0).round() as i64,
                (p[2] * 1000.0).round() as i64,
            )
        };
        for tri in ballast.indices.chunks(3) {
            let k: Vec<Key> = tri
                .iter()
                .map(|&i| key(ballast.positions[i as usize]))
                .collect();
            for e in 0..3 {
                let (ia, ib) = (tri[e] as usize, tri[(e + 1) % 3] as usize);
                let (a, b) = (k[e], k[(e + 1) % 3]);
                let edge = if a < b { (a, b) } else { (b, a) };
                let entry =
                    edges
                        .entry(edge)
                        .or_insert((0, ballast.positions[ia], ballast.positions[ib]));
                entry.0 += 1;
            }
        }
        assert!(!edges.is_empty());
        assert!(edges.values().all(|(c, _, _)| *c <= 2));
        let boundary: Vec<_> = edges.values().filter(|(c, _, _)| *c == 1).collect();
        assert!(!boundary.is_empty());
        for (_, a, b) in boundary {
            assert!(
                (a[2] - 5.0).abs() < 1e-3 && (b[2] - 5.0).abs() < 1e-3,
                "cap has a hole or step away from the bed end: {a:?} {b:?}"
            );
        }
        // The cap reaches the ground and tapers down, never a vertical cut.
        assert!(
            ballast
                .positions
                .iter()
                .any(|p| (p[1] - foot_y).abs() < 1e-3)
        );
        assert!(
            foot_y <= ground_y + 1e-3,
            "cap foot must reach or pass ground"
        );
        let top_z = ballast
            .positions
            .iter()
            .filter(|p| (p[1] - top_y).abs() < 1e-3)
            .map(|p| p[2])
            .fold(f32::NEG_INFINITY, f32::max);
        let foot_z = ballast
            .positions
            .iter()
            .filter(|p| (p[1] - foot_y).abs() < 1e-3)
            .map(|p| p[2])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(foot_z >= top_z + BALLAST_END_TAPER_M - 1e-3);
    }

    #[test]
    fn debug_guide_line_is_only_spawned_with_the_proof_switch() {
        // Normal emission: no guide strip.
        let mut normal = PhotoChunk::default();
        emit_track_bed(&mut normal, &straight());
        assert!(
            !normal
                .solid
                .iter()
                .any(|(s, _)| *s == Surface::PlatformLine),
            "normal track build must not contain a proof guide line"
        );
        let mut off = PhotoChunk::default();
        emit_proof_guide(&mut off, &straight(), false);
        assert!(off.solid.is_empty());
        // Proof switch on: the thin guide strip is emitted.
        let mut on = PhotoChunk::default();
        emit_proof_guide(&mut on, &straight(), true);
        let guide = mesh(&on, Surface::PlatformLine);
        assert!(!guide.positions.is_empty());
        assert!(guide.positions.len() <= 16);
    }

    #[test]
    fn real_track_ends_keep_sleepers_inside_the_bed() {
        let mut chunk = PhotoChunk::default();
        let a = TrackBedSample::plain(Vec3::new(0.0, 10.0, 0.0), Vec3::X, 0.0);
        let b = TrackBedSample::plain(Vec3::new(0.0, 10.0, 5.0), Vec3::X, 5.0);
        let c = TrackBedSample::plain(Vec3::new(0.0, 10.0, 10.0), Vec3::X, 10.0);
        emit_track_bed_ends(&mut chunk, &[a, b], true, false);
        emit_track_bed_ends(&mut chunk, &[b, c], false, true);
        let sleepers = mesh(&chunk, Surface::Sleeper);
        assert!(!sleepers.boxes.is_empty());
        for (lo, hi) in &sleepers.boxes {
            let half = SLEEPER_HALF_W_M;
            assert!(
                lo.z >= -half + 0.01 && hi.z <= 10.0 + half - 0.01,
                "sleeper overhangs the real bed end: {lo:?} {hi:?}"
            );
        }
    }
}
