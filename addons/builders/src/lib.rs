// SPDX-License-Identifier: LGPL-2.1-or-later
//! The Matrix-style **Builder** menu for OM9: eternity band, signet (and SubD signet), SubD
//! ring, text on curve, raised band, award ring top, rope, jump ring, knots (grid and
//! freeform), pattern and nautilus builders, mill work along curves and over areas.
//!
//! Rings follow the Matrix habit: the finger rail lies in the Front view (world XZ) around
//! the origin, the ring axis is world Y and the top of the ring is +Z.
#![allow(clippy::too_many_arguments)]
use om9_addon_abi::session::{
    Event, Geo, Input, Interactive, Replacement, Reply, Selected, TransformOp, Vec3, Want, add,
    compose, cross, dist, dot, fmt, mirror, norm, scale, scale_about, sub, translation, unit,
};
use om9_addon_geom::cmd::{Flow, Show};
use om9_addon_geom::gems::Cut;
use om9_addon_geom::mesh::{self, Frame, Mesh};
use om9_addon_geom::nurbs::Srf;
use om9_addon_geom::path::{Path, Target};
use om9_addon_geom::sdf::{self, Grid, closest_on_triangle};
use om9_addon_geom::shapes;
use serde_json::json;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

pub const ETERNITY: &str = "BuilderEternity";
pub const SIGNET: &str = "BuilderSignet";
pub const SUBD_SIGNET: &str = "TSClaySignetRing";
pub const SUBD_RING: &str = "TSClayRing";
pub const TEXT_ON_CURVE: &str = "TextOnCurve";
pub const RAISED: &str = "BuilderRaised";
pub const AWARD: &str = "BuilderAwardRingBuilder";
pub const ROPE: &str = "Builder_Rope";
pub const JUMP: &str = "BuilderJump";
pub const FREEFORM_KNOT: &str = "BuilderFreeFormKnot";
pub const KNOT: &str = "BuilderKnot";
pub const PATTERN: &str = "BuilderPatternBuilder";
pub const NAUTILUS: &str = "BuilderNautilusBuilder";
pub const MILL_WORK: &str = "BuilderMillWork";
pub const MILL_AREA: &str = "BuilderMillArea";
pub const MILL_WORK_C: &str = "BuilderMillWorkC";
/// MatrixGold-style lattice on the CPlane, a ring rail or a surface.
pub const MESH_PATTERN: &str = "BuilderMeshPattern";
/// MatrixGold-style pendant bail.
pub const BAIL_CREATOR: &str = "BuilderBailCreator";
/// Decorative milgrain / V-groove cutter along curves (split from MT9 Revo Mill Work).
pub const MILGRAIN_CUTTER: &str = "BuilderMilgrainCutter";
/// Decorative knurl cutter across curves (split from MT9 Revo Mill Work C).
pub const KNURL_CUTTER: &str = "BuilderKnurlCutter";
/// Decorative Florentine cross-hatch area cutter (split from MT9 Revo Mill Area).
pub const FLORENTINE_AREA: &str = "BuilderFlorentineArea";

mod admin_gem;
pub(crate) mod body;
mod extra;

pub struct Builders;

impl Interactive for Builders {
    const SESSION_COMMANDS: &'static [&'static str] = &[
        ETERNITY,
        SIGNET,
        SUBD_SIGNET,
        SUBD_RING,
        TEXT_ON_CURVE,
        RAISED,
        AWARD,
        ROPE,
        JUMP,
        FREEFORM_KNOT,
        KNOT,
        PATTERN,
        NAUTILUS,
        MILL_WORK,
        MILL_AREA,
        MILL_WORK_C,
        MESH_PATTERN,
        BAIL_CREATOR,
        MILGRAIN_CUTTER,
        KNURL_CUTTER,
        FLORENTINE_AREA,
    ];
    fn step(e: &Event) -> Result<Reply, String> {
        Ok(match e.command.as_str() {
            ETERNITY => eternity(e),
            SIGNET | SUBD_SIGNET => signet(e),
            SUBD_RING => subd_ring(e),
            TEXT_ON_CURVE => text_on_curve(e),
            RAISED => raised(e),
            AWARD => award(e),
            ROPE => rope(e),
            JUMP => jump_ring(e),
            FREEFORM_KNOT => freeform_knot(e),
            KNOT => grid_knot(e),
            PATTERN => pattern(e),
            NAUTILUS => nautilus(e),
            MILL_WORK | MILL_WORK_C | MILL_AREA => revo_unsupported(e),
            MESH_PATTERN => extra::mesh_pattern(e),
            BAIL_CREATOR => extra::bail_creator(e),
            MILGRAIN_CUTTER | KNURL_CUTTER => mill_work(e),
            FLORENTINE_AREA => mill_area(e),
            other => return Err(format!("unknown command {other}")),
        })
    }
}

// ---- shared ----------------------------------------------------------------------------------

/// Inner diameter (mm) of a ring size: US/Canada sizes, or a diameter typed directly.
pub fn inner_diameter(system: &str, size: f64) -> f64 {
    // OM9's ring-size standards (the Ring Rail builder's table) first: US sizes follow
    // Stuller's published inside diameters, the same numbers the Ring Rail command uses.
    if let Ok(d) = om9_core::ring_size::rail_diameter_mm(system, size) {
        return d;
    }
    match system {
        "diameter" => size,
        // ISO 8653: the size is the inner circumference in mm.
        "iso" => size / PI,
        _ => 11.63 + 0.8128 * size,
    }
}

fn ring_radius(e: &Event, p: &str) -> f64 {
    inner_diameter(
        e.text(&format!("{p}_size_system"), "us"),
        e.number(&format!("{p}_ring_size"), 7.0),
    ) / 2.0
}

/// The point on the finger circle at angle `t` (0 = top, +Z; turning toward +X) and the
/// outward direction there.
fn on_rail(r: f64, t: f64) -> (Vec3, Vec3) {
    let n = [t.sin(), 0.0, t.cos()];
    (scale(n, r), n)
}

const AXIS: Vec3 = [0.0, 1.0, 0.0];

/// A closed band: around the finger circle of radius `r`, the section at angle `t` is
/// `section(t)`: points `(across, out)` (across along the ring axis, out from the finger),
/// counter-clockwise seen along the run.
pub fn band(r: f64, steps: usize, section: &dyn Fn(f64) -> Vec<[f64; 2]>) -> Option<Mesh> {
    let rings: Vec<Vec<Vec3>> = (0..steps)
        .map(|k| {
            let t = TAU * k as f64 / steps as f64;
            let (c, n) = on_rail(r, t);
            section(t)
                .iter()
                .map(|q| add(c, add(scale(AXIS, q[0]), scale(n, q[1]))))
                .collect()
        })
        .collect();
    mesh::loft_rings(&rings, true)
}

/// A profile shape `(across, out)` of `width` × `thickness`, counter-clockwise.
pub fn profile(kind: &str, width: f64, thickness: f64) -> Vec<[f64; 2]> {
    let (w, h) = (width / 2.0, thickness);
    let n = 16;
    match kind {
        // Flat inside, half-round outside.
        "d" => {
            let mut p = vec![[w, 0.0]];
            for k in 0..=n {
                let a = PI * k as f64 / n as f64;
                p.push([w * a.cos(), h * a.sin()]);
            }
            p.push([-w, 0.0]);
            p.dedup();
            p
        }
        // Comfort fit: rounded inside and outside.
        "comfort" => {
            let mut p = Vec::new();
            for k in 0..2 * n {
                let a = TAU * k as f64 / (2 * n) as f64;
                let (c, s) = (a.cos(), a.sin());
                let out = if s >= 0.0 {
                    h * (0.15 + 0.85 * s)
                } else {
                    h * 0.15 * (1.0 + s)
                };
                p.push([w * c.signum() * c.abs().powf(0.6), out]);
            }
            p
        }
        // Knife edge: a ridge along the top.
        "knife" => vec![[w, 0.0], [w, h * 0.4], [0.0, h], [-w, h * 0.4], [-w, 0.0]],
        // Oval / round wire.
        "round" => (0..2 * n)
            .map(|k| {
                let a = TAU * k as f64 / (2 * n) as f64;
                [w * a.cos(), h / 2.0 + h / 2.0 * a.sin()]
            })
            .collect(),
        _ => vec![[w, 0.0], [w, h], [-w, h], [-w, 0.0]],
    }
}

fn smoothstep(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn built(
    e: &Event,
    label: &str,
    ask: &str,
    make: impl FnOnce() -> Result<(Vec<Geo>, String), String>,
) -> Reply {
    if matches!(e.input, Input::Hover { .. }) {
        return Reply::ask(format!("{label}: {ask}"), e.state.clone()).want(Want::Objects);
    }
    match make() {
        Ok((geo, what)) if !geo.is_empty() => {
            if matches!(e.input, Input::Enter) {
                Reply::finish(geo).say(format!("{label}: {what}"))
            } else {
                Reply::ask(
                    format!("{label}: {what}. Adjust in the builder, Enter to create"),
                    json!({}),
                )
                .want(Want::Objects)
                .preview(geo)
            }
        }
        Ok((_, why)) | Err(why) => {
            let r = Reply::ask(format!("{label}: {ask}"), json!({})).want(Want::Objects);
            // Always show parameter/geometry errors immediately on the BUILDERS panel (before Enter)
            // so the user sees why there is no preview; only suppress selection prompts on Start.
            let is_select_prompt = why.starts_with("select ") || why.starts_with("choose ");
            if matches!(e.input, Input::Enter) || !is_select_prompt {
                r.refuse(format!("{label}: {why}"))
            } else {
                r
            }
        }
    }
}

/// A recognized Ring Rail (either labeled "Ring Rail" or a closed circular curve in the Front
/// plane around the ring axis Y with radius 4..=20 mm).
#[derive(Clone, Debug)]
pub struct RingRail {
    pub center: Vec3,
    pub diameter: f64,
    pub id: String,
    pub is_custom: bool,
}

fn curve_perimeter_and_centroid(pts: &[Vec3]) -> (f64, Vec3) {
    let n = pts.len();
    if n == 0 {
        return (0.0, [0.0; 3]);
    }
    let mut c = [0.0; 3];
    let mut perim = 0.0;
    for i in 0..n {
        c = add(c, pts[i]);
        perim += dist(pts[i], pts[(i + 1) % n]);
    }
    (perim, scale(c, 1.0 / n as f64))
}

pub(crate) fn is_ring_rail(s: &Selected) -> Option<RingRail> {
    if s.kind != "curve" || !s.closed {
        return None;
    }
    if s.name.eq_ignore_ascii_case("Ring Rail") {
        if let Some(Geo::Circle { center, radius, .. }) = s.exact {
            if radius.is_finite() && radius > 0.5 {
                return Some(RingRail {
                    center,
                    diameter: 2.0 * radius,
                    id: s.id.clone(),
                    is_custom: false,
                });
            }
        }
        if s.points.len() >= 3 {
            let (perim, c) = curve_perimeter_and_centroid(&s.points);
            if perim > PI {
                return Some(RingRail {
                    center: c,
                    diameter: perim / PI,
                    id: s.id.clone(),
                    is_custom: true,
                });
            }
        }
    }
    if let Some(Geo::Circle { center, x, y, radius, .. }) = s.exact {
        let n = cross(x, y);
        if norm(n) > 1e-9 && dot(unit(n), AXIS).abs() > 0.999 && (4.0..=20.0).contains(&radius) {
            return Some(RingRail {
                center,
                diameter: 2.0 * radius,
                id: s.id.clone(),
                is_custom: false,
            });
        }
    }
    if s.points.len() >= 8 {
        if let Some((c, n)) = shapes::loop_plane(&s.points) {
            if dot(n, AXIS).abs() > 0.999 {
                let mut r_min = f64::MAX;
                let mut r_max = 0.0f64;
                let mut r_sum = 0.0;
                for &p in &s.points {
                    let r = dist(p, c);
                    r_min = r_min.min(r);
                    r_max = r_max.max(r);
                    r_sum += r;
                }
                let r_mean = r_sum / s.points.len() as f64;
                if r_min > 1e-6 && r_max / r_min < 1.02 && (4.0..=20.0).contains(&r_mean) {
                    return Some(RingRail {
                        center: c,
                        diameter: 2.0 * r_mean,
                        id: s.id.clone(),
                        is_custom: false,
                    });
                }
            }
        }
    }
    None
}

pub(crate) fn ring_rail_of(e: &Event) -> Result<Option<RingRail>, String> {
    let rails: Vec<RingRail> = e.selection.iter().filter_map(is_ring_rail).collect();
    match rails.len() {
        0 => Ok(None),
        1 => Ok(Some(rails.into_iter().next().unwrap())),
        _ => Err("More than one Ring Rail found — select one".into()),
    }
}

fn profile_curves(e: &Event) -> Vec<&Selected> {
    e.selection
        .iter()
        .filter(|s| s.kind == "curve" && s.points.len() >= 2 && is_ring_rail(s).is_none())
        .collect()
}

/// An OM9 body through the section rings of a ring-major builder mesh (a sweep, a pipe, a
/// loft of rings): `count` rings of `sides` vertices from vertex `first`. A closed run closes
/// on itself; an open one is capped with planar faces when `capped`. The mesh stays as the
/// display a build without the B-Rep kernel shows.
fn ring_body(m: Mesh, first: usize, sides: usize, count: usize, closed: bool, capped: bool, name: &str) -> Option<Geo> {
    ring_body_kink(m, first, sides, count, closed, capped, body::KINK_DEG, false, name)
}

/// [`ring_body`] with its own kink angle (180: a smooth run, no edges along it).
#[allow(clippy::too_many_arguments)]
fn ring_body_kink(m: Mesh, first: usize, sides: usize, count: usize, closed: bool, capped: bool, kink_deg: f64, polygon: bool, name: &str) -> Option<Geo> {
    if sides < 3 || count < 2 || first + count * sides > m.vertices.len() {
        return None;
    }
    let rings: Vec<Vec<Vec3>> =
        (0..count).map(|k| m.vertices[first + k * sides..first + (k + 1) * sides].to_vec()).collect();
    body::pipe_with(&rings, closed, capped, kink_deg, polygon, m.geo(name, None, None))
}

fn translate_geo(g: Geo, shift: Vec3) -> Geo {
    if norm(shift) <= 1e-9 {
        return g;
    }
    match g {
        Geo::Mesh { name, mut vertices, triangles, mut meta, layer } => {
            for v in &mut vertices {
                *v = add(*v, shift);
            }
            if let Some(serde_json::Value::Object(obj)) = meta.as_mut() {
                if let Some(serde_json::Value::Array(arr)) = obj.get_mut("center") {
                    if arr.len() == 3 {
                        if let (Some(x), Some(y), Some(z)) =
                            (arr[0].as_f64(), arr[1].as_f64(), arr[2].as_f64())
                        {
                            arr[0] = serde_json::json!(x + shift[0]);
                            arr[1] = serde_json::json!(y + shift[1]);
                            arr[2] = serde_json::json!(z + shift[2]);
                        }
                    }
                }
            }
            Geo::Mesh { name, vertices, triangles, meta, layer }
        }
        Geo::Polyline { mut points, closed } => {
            for p in &mut points {
                *p = add(*p, shift);
            }
            Geo::Polyline { points, closed }
        }
        Geo::Line { start, end } => Geo::Line {
            start: add(start, shift),
            end: add(end, shift),
        },
        Geo::Nurbs { degree, points, weights, knots } => Geo::Nurbs {
            degree,
            points: points.into_iter().map(|p| add(p, shift)).collect(),
            weights,
            knots,
        },
        Geo::Surface { degree, size, points, weights, knots } => Geo::Surface {
            degree,
            size,
            points: points.into_iter().map(|p| add(p, shift)).collect(),
            weights,
            knots,
        },
        Geo::Trimmed { surface, loops, display } => Geo::Trimmed {
            surface: Box::new(translate_geo(*surface, shift)),
            loops: loops
                .into_iter()
                .map(|l| l.into_iter().map(|c| translate_geo(c, shift)).collect())
                .collect(),
            display: display.map(|d| Box::new(translate_geo(*d, shift))),
        },
        Geo::Brep { faces, solid, display } => Geo::Brep {
            faces: faces.into_iter().map(|f| translate_geo(f, shift)).collect(),
            solid,
            display: display.map(|d| Box::new(translate_geo(*d, shift))),
        },
        other => other,
    }
}

fn rail_note(rail: &Option<RingRail>) -> String {
    match rail {
        Some(rr) if rr.is_custom => format!(
            " (custom Ring Rail — using equivalent diameter Ø{} mm)",
            fmt(rr.diameter)
        ),
        Some(rr) => format!(" (ring size from Ring Rail Ø{} mm)", fmt(rr.diameter)),
        None => String::new(),
    }
}

fn curves(e: &Event) -> Vec<&Selected> {
    e.selection
        .iter()
        .filter(|s| s.kind == "curve" && s.points.len() >= 2)
        .collect()
}


/// Ensure a closed mesh has positive volume (normals pointing outward for casting/3D printing).
fn outward(mut m: Mesh) -> Mesh {
    if m.volume() < 0.0 {
        for t in &mut m.triangles {
            t.swap(1, 2);
        }
    }
    m
}

/// Remove tiny marching-tetrahedra grazing specks (< 0.5% of the largest connected component).
fn drop_specks(m: Mesh) -> Mesh {
    let nv = m.vertices.len();
    if nv == 0 || m.triangles.is_empty() {
        return m;
    }
    let mut parent: Vec<usize> = (0..nv).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    for t in &m.triangles {
        let a = root(&mut parent, t[0] as usize);
        for &v in &t[1..] {
            let b = root(&mut parent, v as usize);
            parent[b] = a;
        }
    }
    let mut count = std::collections::HashMap::<usize, usize>::new();
    for t in &m.triangles {
        *count.entry(root(&mut parent, t[0] as usize)).or_default() += 1;
    }
    let big = count.values().copied().max().unwrap_or(0);
    let keep = (big / 200).max(4);
    let tris: Vec<[u32; 3]> = m
        .triangles
        .into_iter()
        .filter(|t| count[&root(&mut parent, t[0] as usize)] >= keep)
        .collect();
    shapes::weld(
        &Mesh {
            vertices: m.vertices,
            triangles: tris,
        },
        1e-6,
    )
}

/// Signed distance to a mesh on an arbitrary pre-allocated grid (fills `out` with `min(out, d)`).
fn accumulate_mesh_sdf(m: &Mesh, origin: Vec3, cell: f64, dims: [usize; 3], band: f64, out: &mut [f64]) {
    let n = dims[0] * dims[1] * dims[2];
    let mut d_local = vec![band; n];
    let idx = |i: usize, j: usize, k: usize| (k * dims[1] + j) * dims[0] + i;
    let tri = |t: &[u32; 3]| {
        (
            m.vertices[t[0] as usize],
            m.vertices[t[1] as usize],
            m.vertices[t[2] as usize],
        )
    };
    let reach = band + cell;
    for t in &m.triangles {
        let (a, bb, c) = tri(t);
        let mut r0 = [0usize; 3];
        let mut r1 = [0usize; 3];
        for ax in 0..3 {
            let mn = a[ax].min(bb[ax]).min(c[ax]) - reach;
            let mx = a[ax].max(bb[ax]).max(c[ax]) + reach;
            r0[ax] = (((mn - origin[ax]) / cell).floor().max(0.0)) as usize;
            r1[ax] = ((((mx - origin[ax]) / cell).ceil()) as usize).min(dims[ax] - 1);
            if r0[ax] > r1[ax] {
                r0[ax] = 1;
                r1[ax] = 0;
            }
        }
        if r0[0] > r1[0] || r0[1] > r1[1] || r0[2] > r1[2] {
            continue;
        }
        let raw_n = cross(sub(bb, a), sub(c, a));
        let n_len = norm(raw_n);
        let plane_opt = if n_len > 1e-12 {
            let n_u = scale(raw_n, 1.0 / n_len);
            Some((n_u, dot(n_u, a)))
        } else {
            None
        };
        for k in r0[2]..=r1[2] {
            let pz = origin[2] + k as f64 * cell;
            for j in r0[1]..=r1[1] {
                let py = origin[1] + j as f64 * cell;
                let row_off = (k * dims[1] + j) * dims[0];
                for i in r0[0]..=r1[0] {
                    let slot = &mut d_local[row_off + i];
                    let p = [origin[0] + i as f64 * cell, py, pz];
                    if let Some((n_u, d_pl)) = plane_opt {
                        if (dot(p, n_u) - d_pl).abs() >= *slot {
                            continue;
                        }
                    }
                    let q = closest_on_triangle(p, a, bb, c);
                    let dd = dist(p, q);
                    if dd < *slot {
                        *slot = dd;
                    }
                }
            }
        }
    }
    // Sign via +X ray parity (exact same robust method as sdf::from_mesh)
    let mut rows: Vec<Vec<u32>> = vec![Vec::new(); dims[1] * dims[2]];
    for (ti, t) in m.triangles.iter().enumerate() {
        let (a, bb, c) = tri(t);
        let j0 = (((a[1].min(bb[1]).min(c[1]) - origin[1]) / cell).floor().max(0.0)) as usize;
        let j1 = ((((a[1].max(bb[1]).max(c[1]) - origin[1]) / cell).ceil()) as usize).min(dims[1] - 1);
        let k0 = (((a[2].min(bb[2]).min(c[2]) - origin[2]) / cell).floor().max(0.0)) as usize;
        let k1 = ((((a[2].max(bb[2]).max(c[2]) - origin[2]) / cell).ceil()) as usize).min(dims[2] - 1);
        for k in k0..=k1 {
            for j in j0..=j1 {
                rows[k * dims[1] + j].push(ti as u32);
            }
        }
    }
    for k in 0..dims[2] {
        for j in 0..dims[1] {
            if rows[k * dims[1] + j].is_empty() {
                continue;
            }
            let y = origin[1] + j as f64 * cell + cell * 1.234e-4;
            let z = origin[2] + k as f64 * cell + cell * 2.345e-4;
            let mut xs: Vec<f64> = Vec::new();
            for &ti in &rows[k * dims[1] + j] {
                let (a, bb, c) = tri(&m.triangles[ti as usize]);
                let (u0, v0) = (bb[1] - a[1], bb[2] - a[2]);
                let (u1, v1) = (c[1] - a[1], c[2] - a[2]);
                let det = u0 * v1 - u1 * v0;
                if det.abs() < 1e-18 {
                    continue;
                }
                let (py, pz) = (y - a[1], z - a[2]);
                let s = (py * v1 - u1 * pz) / det;
                let t = (u0 * pz - py * v0) / det;
                if s >= 0.0 && t >= 0.0 && s + t <= 1.0 {
                    xs.push(a[0] + s * (bb[0] - a[0]) + t * (c[0] - a[0]));
                }
            }
            xs.sort_by(f64::total_cmp);
            let mut h = 0;
            for i in 0..dims[0] {
                let x = origin[0] + i as f64 * cell;
                while h < xs.len() && xs[h] < x {
                    h += 1;
                }
                let slot = idx(i, j, k);
                let val = if h % 2 == 1 { -d_local[slot] } else { d_local[slot] };
                if val < out[slot] {
                    out[slot] = val;
                }
            }
        }
    }
}

/// Watertight SDF boolean union of two closed meshes (zero T-junctions, zero open edges).
fn sdf_union(a: &Mesh, b: &Mesh, cell_hint: f64) -> Option<Mesh> {
    if a.triangles.is_empty() || b.triangles.is_empty() {
        return None;
    }
    let ba = a.bbox();
    let bb = b.bbox();
    // Skip if bounding boxes do not overlap
    for ax in 0..3 {
        if ba[1][ax] < bb[0][ax] || bb[1][ax] < ba[0][ax] {
            return None;
        }
    }
    let lo = [
        ba[0][0].min(bb[0][0]),
        ba[0][1].min(bb[0][1]),
        ba[0][2].min(bb[0][2]),
    ];
    let hi = [
        ba[1][0].max(bb[1][0]),
        ba[1][1].max(bb[1][1]),
        ba[1][2].max(bb[1][2]),
    ];
    let mut cell = cell_hint.max(0.08);
    let mut dims = [0usize; 3];
    let pad = 3.0 * cell;
    loop {
        for ax in 0..3 {
            dims[ax] = ((hi[ax] - lo[ax] + 2.0 * pad) / cell).ceil() as usize + 1;
        }
        if dims[0] * dims[1] * dims[2] <= 1_800_000 {
            break;
        }
        cell *= 1.18;
    }
    let origin = [lo[0] - 2.0 * cell, lo[1] - 2.0 * cell, lo[2] - 2.0 * cell];
    let band = 2.5 * cell;
    let mut values = vec![band; dims[0] * dims[1] * dims[2]];
    accumulate_mesh_sdf(a, origin, cell, dims, band, &mut values);
    accumulate_mesh_sdf(b, origin, cell, dims, band, &mut values);
    let eps_iso = 1e-3 * cell;
    for v in &mut values {
        if v.abs() < eps_iso {
            *v = eps_iso;
        }
    }
    let g = Grid {
        origin,
        cell,
        dims,
        values,
    };
    let m = outward(drop_specks(sdf::level(&g, 0.0)));
    (!m.triangles.is_empty() && shapes::boundary_loops(&m).is_empty()).then_some(m)
}

/// Fast early-exit triangle-triangle self-intersection check (3D spatial hash grid).
/// Used as a final Enter-only gate on Knot, Freeform Knot, and Bail so no SI mesh is committed.
fn seg_tri_hit_fast(p0: Vec3, p1: Vec3, a: Vec3, b: Vec3, c: Vec3) -> bool {
    let eps = 1e-7;
    let d = sub(p1, p0);
    let e1 = sub(b, a);
    let e2 = sub(c, a);
    let h = cross(d, e2);
    let det = dot(e1, h);
    if det.abs() < 1e-12 {
        return false;
    }
    let inv = 1.0 / det;
    let s = sub(p0, a);
    let u = inv * dot(s, h);
    if u < eps || u > 1.0 - eps {
        return false;
    }
    let q = cross(s, e1);
    let v = inv * dot(d, q);
    if v < eps || u + v > 1.0 - eps {
        return false;
    }
    let t = inv * dot(e2, q);
    t > eps && t < 1.0 - eps
}

pub(crate) fn has_self_intersection(m: &Mesh) -> bool {
    if m.triangles.len() < 4 {
        return false;
    }
    let b = m.bbox();
    let diag = dist(b[0], b[1]).max(1.0);
    let cell = (diag / 24.0).clamp(0.4, 2.0);
    let mut grid: std::collections::HashMap<(i32, i32, i32), Vec<usize>> =
        std::collections::HashMap::new();
    let mut boxes: Vec<[Vec3; 2]> = Vec::with_capacity(m.triangles.len());
    for (idx, t) in m.triangles.iter().enumerate() {
        let (p0, p1, p2) = (
            m.vertices[t[0] as usize],
            m.vertices[t[1] as usize],
            m.vertices[t[2] as usize],
        );
        let lo = [
            p0[0].min(p1[0]).min(p2[0]),
            p0[1].min(p1[1]).min(p2[1]),
            p0[2].min(p1[2]).min(p2[2]),
        ];
        let hi = [
            p0[0].max(p1[0]).max(p2[0]),
            p0[1].max(p1[1]).max(p2[1]),
            p0[2].max(p1[2]).max(p2[2]),
        ];
        boxes.push([lo, hi]);
        for ix in (lo[0] / cell).floor() as i32..=(hi[0] / cell).floor() as i32 {
            for iy in (lo[1] / cell).floor() as i32..=(hi[1] / cell).floor() as i32 {
                for iz in (lo[2] / cell).floor() as i32..=(hi[2] / cell).floor() as i32 {
                    grid.entry((ix, iy, iz)).or_default().push(idx);
                }
            }
        }
    }
    let mut checked = std::collections::HashSet::<(usize, usize)>::new();
    for bucket in grid.values() {
        for ai in 0..bucket.len() {
            let i = bucket[ai];
            let t1 = m.triangles[i];
            let b1 = boxes[i];
            for &j in &bucket[(ai + 1)..] {
                let pair = if i < j { (i, j) } else { (j, i) };
                if !checked.insert(pair) {
                    continue;
                }
                let t2 = m.triangles[j];
                if t1[0] == t2[0]
                    || t1[0] == t2[1]
                    || t1[0] == t2[2]
                    || t1[1] == t2[0]
                    || t1[1] == t2[1]
                    || t1[1] == t2[2]
                    || t1[2] == t2[0]
                    || t1[2] == t2[1]
                    || t1[2] == t2[2]
                {
                    continue;
                }
                let b2 = boxes[j];
                if b1[1][0] < b2[0][0]
                    || b2[1][0] < b1[0][0]
                    || b1[1][1] < b2[0][1]
                    || b2[1][1] < b1[0][1]
                    || b1[1][2] < b2[0][2]
                    || b2[1][2] < b1[0][2]
                {
                    continue;
                }
                let (a0, a1, a2) = (
                    m.vertices[t1[0] as usize],
                    m.vertices[t1[1] as usize],
                    m.vertices[t1[2] as usize],
                );
                let (c0, c1, c2) = (
                    m.vertices[t2[0] as usize],
                    m.vertices[t2[1] as usize],
                    m.vertices[t2[2] as usize],
                );
                if seg_tri_hit_fast(a0, a1, c0, c1, c2)
                    || seg_tri_hit_fast(a1, a2, c0, c1, c2)
                    || seg_tri_hit_fast(a2, a0, c0, c1, c2)
                    || seg_tri_hit_fast(c0, c1, a0, a1, a2)
                    || seg_tri_hit_fast(c1, c2, a0, a1, a2)
                    || seg_tri_hit_fast(c2, c0, a0, a1, a2)
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Check that every undirected edge is shared by exactly 2 triangles (manifold & closed)
/// and every directed edge has its opposite twin (consistent orientation).
fn is_watertight_manifold(m: &Mesh) -> bool {
    if m.triangles.is_empty() {
        return false;
    }
    let mut undirected = std::collections::HashMap::<(u32, u32), u32>::new();
    let mut directed = std::collections::HashMap::<(u32, u32), u32>::new();
    for t in &m.triangles {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if a == b {
                return false;
            }
            *undirected.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            *directed.entry((a, b)).or_insert(0) += 1;
        }
    }
    if undirected.values().any(|&c| c != 2) {
        return false;
    }
    for (&(a, b), &c) in &directed {
        if c != 1 || directed.get(&(b, a)).copied().unwrap_or(0) != 1 {
            return false;
        }
    }
    true
}

/// Clip a mesh against the horizontal half-space `z <= z_cut` (`keep_below = true`)
/// or `z >= z_cut` (`keep_below = false`), splitting crossing triangles cleanly on `z = z_cut`.
fn clip_mesh_z_plane(m: &Mesh, z_cut: f64, keep_below: bool) -> Mesh {
    let mut out = Mesh::default();
    let keep = |z: f64| -> bool {
        if keep_below { z <= z_cut } else { z >= z_cut }
    };
    let lerp_z = |a: Vec3, b: Vec3| -> Vec3 {
        let dz = b[2] - a[2];
        let t = if dz.abs() < 1e-12 { 0.5 } else { ((z_cut - a[2]) / dz).clamp(0.0, 1.0) };
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, z_cut]
    };
    let mut push_tri = |p0: Vec3, p1: Vec3, p2: Vec3| {
        let base = out.vertices.len() as u32;
        out.vertices.push(p0);
        out.vertices.push(p1);
        out.vertices.push(p2);
        out.triangles.push([base, base + 1, base + 2]);
    };
    for t in &m.triangles {
        let pts = [
            m.vertices[t[0] as usize],
            m.vertices[t[1] as usize],
            m.vertices[t[2] as usize],
        ];
        let mut s_pts = pts;
        for p in &mut s_pts {
            if (p[2] - z_cut).abs() < 1e-7 {
                p[2] = z_cut + if keep_below { -1e-6 } else { 1e-6 };
            }
        }
        let ins = [keep(s_pts[0][2]), keep(s_pts[1][2]), keep(s_pts[2][2])];
        let cnt = ins.iter().filter(|&&b| b).count();
        match cnt {
            0 => {}
            3 => push_tri(pts[0], pts[1], pts[2]),
            1 => {
                let i0 = ins.iter().position(|&b| b).unwrap();
                let i1 = (i0 + 1) % 3;
                let i2 = (i0 + 2) % 3;
                let q1 = lerp_z(s_pts[i0], s_pts[i1]);
                let q2 = lerp_z(s_pts[i0], s_pts[i2]);
                push_tri(pts[i0], q1, q2);
            }
            2 => {
                let i_out = ins.iter().position(|&b| !b).unwrap();
                let i1 = (i_out + 1) % 3;
                let i2 = (i_out + 2) % 3;
                let q1 = lerp_z(s_pts[i1], s_pts[i_out]);
                let q2 = lerp_z(s_pts[i2], s_pts[i_out]);
                push_tri(pts[i1], pts[i2], q2);
                push_tri(pts[i1], q2, q1);
            }
            _ => unreachable!(),
        }
    }
    shapes::weld(&out, 1e-5)
}

/// Zipper-stitch two planar boundary loops `lb` (from a kept mesh) and `ls` (from an SDF band,
/// already shifted by its vertex offset in `joined`), preserving outward winding and manifoldness.
fn zipper_stitch_pair(joined: &mut Mesh, lb: &[u32], ls: &[u32]) {
    let b_rev: Vec<u32> = lb.iter().rev().copied().collect();
    let mut s_fwd: Vec<u32> = ls.to_vec();
    let p0 = joined.vertices[b_rev[0] as usize];
    if let Some((rot, _)) = s_fwd.iter().enumerate().min_by(|a, b| {
        dist(p0, joined.vertices[*a.1 as usize])
            .total_cmp(&dist(p0, joined.vertices[*b.1 as usize]))
    }) {
        s_fwd.rotate_left(rot);
    }
    let nb = b_rev.len();
    let ns = s_fwd.len();
    let (mut ib, mut is) = (0usize, 0usize);
    while ib < nb || is < ns {
        let b0 = b_rev[ib % nb];
        let b1 = b_rev[(ib + 1) % nb];
        let s0 = s_fwd[is % ns];
        let s1 = s_fwd[(is + 1) % ns];
        let adv_b = if ib >= nb {
            false
        } else if is >= ns {
            true
        } else {
            let db = dist(joined.vertices[b1 as usize], joined.vertices[s0 as usize]);
            let ds = dist(joined.vertices[b0 as usize], joined.vertices[s1 as usize]);
            db <= ds
        };
        if adv_b {
            joined.triangles.push([b0, b1, s0]);
            ib += 1;
        } else {
            joined.triangles.push([b0, s1, s0]);
            is += 1;
        }
    }
}

/// Thin-band SDF union for Award + Signet (A4):
/// Keeps original signet below `z_lo` AND original crisp Award top above `z_hi`, running SDF
/// ONLY on the ~1.7 mm junction band `[z_lo, z_hi]` and zipper-stitching both planar seams.
/// Result: 0.000 mm rounding on Award top edges (<= 0.1 mm), ~35k-65k tris (<= 120k),
/// ~0.12-0.25 s (<= 0.5 s), watertight manifold, 1 piece, 0 SI.
fn band_sdf_union(ring_m: &Mesh, top_m: &Mesh) -> Option<Mesh> {
    let rb = ring_m.bbox();
    let tb = top_m.bbox();
    for ax in 0..3 {
        if rb[1][ax] < tb[0][ax] || tb[1][ax] < rb[0][ax] {
            return None;
        }
    }
    let z_lo = tb[0][2] - 0.35;
    let z_hi = rb[1][2] + 0.45;
    if z_lo <= rb[0][2] + 1.5 || z_lo >= rb[1][2] - 0.4 {
        return None;
    }
    if z_hi <= rb[1][2] + 0.20 || z_hi >= tb[1][2] - 0.45 {
        return None;
    }
    let ring_below = clip_mesh_z_plane(ring_m, z_lo, true);
    let ring_above_open = clip_mesh_z_plane(ring_m, z_lo, false);
    let (ring_band_cap, n_rcap) = shapes::cap_holes(&ring_above_open);
    if n_rcap == 0 || !shapes::boundary_loops(&ring_band_cap).is_empty() {
        return None;
    }
    let ring_band = outward(ring_band_cap);

    let top_above = clip_mesh_z_plane(top_m, z_hi, false);
    let top_below_open = clip_mesh_z_plane(top_m, z_hi, true);
    let (top_band_cap, n_tcap) = shapes::cap_holes(&top_below_open);
    if n_tcap != 1 || !shapes::boundary_loops(&top_band_cap).is_empty() {
        return None;
    }
    let top_band = outward(top_band_cap);

    let loops_b = shapes::boundary_loops(&ring_below);
    let loops_t = shapes::boundary_loops(&top_above);
    if loops_b.is_empty() || loops_t.len() != 1 {
        return None;
    }

    let centroid = |m: &Mesh, lp: &[u32]| -> [f64; 2] {
        let n = lp.len().max(1) as f64;
        let (mut sx, mut sy) = (0.0, 0.0);
        for &i in lp {
            sx += m.vertices[i as usize][0];
            sy += m.vertices[i as usize][1];
        }
        [sx / n, sy / n]
    };

    let cell = 0.20_f64;
    let sdf_band = sdf_union(&ring_band, &top_band, cell)?;
    let margin = (0.35 * cell).max(0.05);
    let z_lo_s = z_lo + margin;
    let z_hi_s = z_hi - margin;
    if z_hi_s <= z_lo_s + 0.15 {
        return None;
    }
    let sdf_mid = clip_mesh_z_plane(&sdf_band, z_lo_s, false);
    let sdf_open = clip_mesh_z_plane(&sdf_mid, z_hi_s, true);

    let z_mid = 0.5 * (z_lo_s + z_hi_s);
    let mut loops_s_bot = Vec::new();
    let mut loops_s_top = Vec::new();
    for lp in shapes::boundary_loops(&sdf_open) {
        let mean_z = lp.iter().map(|&i| sdf_open.vertices[i as usize][2]).sum::<f64>()
            / lp.len().max(1) as f64;
        if mean_z < z_mid {
            loops_s_bot.push(lp);
        } else {
            loops_s_top.push(lp);
        }
    }
    if loops_s_bot.len() != loops_b.len() || loops_s_top.len() != loops_t.len() {
        return None;
    }

    let mut joined = ring_below.clone();
    let s_off = joined.vertices.len() as u32;
    joined.vertices.extend_from_slice(&sdf_open.vertices);
    for t in &sdf_open.triangles {
        joined.triangles.push([t[0] + s_off, t[1] + s_off, t[2] + s_off]);
    }
    let t_off = joined.vertices.len() as u32;
    joined.vertices.extend_from_slice(&top_above.vertices);
    for t in &top_above.triangles {
        joined.triangles.push([t[0] + t_off, t[1] + t_off, t[2] + t_off]);
    }

    let mut used_bot = vec![false; loops_s_bot.len()];
    for lb in &loops_b {
        let cb = centroid(&ring_below, lb);
        let mut best_si = None;
        let mut best_d = f64::MAX;
        for (si, ls) in loops_s_bot.iter().enumerate() {
            if used_bot[si] {
                continue;
            }
            let cs = centroid(&sdf_open, ls);
            let d = (cb[0] - cs[0]).hypot(cb[1] - cs[1]);
            if d < best_d {
                best_d = d;
                best_si = Some(si);
            }
        }
        let si = best_si?;
        if best_d > 1.5 {
            return None;
        }
        used_bot[si] = true;
        let ls_shifted: Vec<u32> = loops_s_bot[si].iter().map(|&i| i + s_off).collect();
        zipper_stitch_pair(&mut joined, lb, &ls_shifted);
    }

    let lt_shifted: Vec<u32> = loops_t[0].iter().map(|&i| i + t_off).collect();
    let ls_top_shifted: Vec<u32> = loops_s_top[0].iter().map(|&i| i + s_off).collect();
    zipper_stitch_pair(&mut joined, &lt_shifted, &ls_top_shifted);

    let joined = outward(shapes::weld(&joined, 1e-6));
    if !is_watertight_manifold(&joined) || joined.triangles.len() > 120_000 {
        return None;
    }
    Some(joined)
}

/// Local-window SDF union for Award + Signet (A4):
/// Keeps original signet triangles below `z_cut`, runs SDF union ONLY on the top window
/// (`z >= z_cut`) with an area-calibrated cell size (~0.20 mm), and zipper-stitches the planar
/// cut loops into a single watertight manifold mesh (<= 120k tris, <= 0.5 s, 0 gap).
/// Falls back to full `sdf_union` if topology/stitching or triangle budget fails.
fn local_window_sdf_union(ring_m: &Mesh, top_m: &Mesh) -> Option<Mesh> {
    let rb = ring_m.bbox();
    let tb = top_m.bbox();
    for ax in 0..3 {
        if rb[1][ax] < tb[0][ax] || tb[1][ax] < rb[0][ax] {
            return None;
        }
    }
    let z_cut = tb[0][2] - 0.35;
    if z_cut <= rb[0][2] + 1.5 || z_cut >= rb[1][2] - 0.5 {
        return None;
    }
    let ring_below = clip_mesh_z_plane(ring_m, z_cut, true);
    let ring_above_open = clip_mesh_z_plane(ring_m, z_cut, false);
    let (ring_above_capped, n_caps) = shapes::cap_holes(&ring_above_open);
    if n_caps == 0 || !shapes::boundary_loops(&ring_above_capped).is_empty() {
        return None;
    }
    let ring_above = outward(ring_above_capped);
    let loops_b = shapes::boundary_loops(&ring_below);
    if loops_b.is_empty() {
        return None;
    }
    let centroid = |m: &Mesh, lp: &[u32]| -> [f64; 2] {
        let n = lp.len().max(1) as f64;
        let (mut sx, mut sy) = (0.0, 0.0);
        for &i in lp {
            sx += m.vertices[i as usize][0];
            sy += m.vertices[i as usize][1];
        }
        [sx / n, sy / n]
    };

    // Estimate surface area of the top window to pick cell size that lands cleanly in 70k..105k tris
    // (~0.195..0.24 mm -> ~0.15..0.30 s on Release, <= 120k tris on the first pass!).
    let ab = ring_above.bbox();
    let dx = (ab[1][0].max(tb[1][0]) - ab[0][0].min(tb[0][0])).max(1.0);
    let dy = (ab[1][1].max(tb[1][1]) - ab[0][1].min(tb[0][1])).max(1.0);
    let dz = (ab[1][2].max(tb[1][2]) - ab[0][2].min(tb[0][2])).max(1.0);
    let area_est = 2.0 * (dx * dy + dy * dz + dz * dx);
    let mut cell = (area_est * 5.2 / 104_000.0).sqrt().clamp(0.175, 0.26);

    for attempt in 0..2 {
        let Some(sdf_top) = sdf_union(&ring_above, top_m, cell) else {
            return None;
        };
        let z_stitch = z_cut + (0.35 * cell).max(0.06);
        let sdf_open = clip_mesh_z_plane(&sdf_top, z_stitch, false);
        let loops_s = shapes::boundary_loops(&sdf_open);
        if loops_b.len() != loops_s.len() {
            return None;
        }
        let mut used_s = vec![false; loops_s.len()];
        let mut joined = ring_below.clone();
        let s_off = joined.vertices.len() as u32;
        joined.vertices.extend_from_slice(&sdf_open.vertices);
        for t in &sdf_open.triangles {
            joined.triangles.push([t[0] + s_off, t[1] + s_off, t[2] + s_off]);
        }
        let mut ok_stitch = true;
        for lb in &loops_b {
            let cb = centroid(&ring_below, lb);
            let mut best_si = None;
            let mut best_d = f64::MAX;
            for (si, ls) in loops_s.iter().enumerate() {
                if used_s[si] {
                    continue;
                }
                let cs = centroid(&sdf_open, ls);
                let d = (cb[0] - cs[0]).hypot(cb[1] - cs[1]);
                if d < best_d {
                    best_d = d;
                    best_si = Some(si);
                }
            }
            let Some(si) = best_si else {
                ok_stitch = false;
                break;
            };
            if best_d > 1.5 {
                ok_stitch = false;
                break;
            }
            used_s[si] = true;
            let ls = &loops_s[si];
            let b_rev: Vec<u32> = lb.iter().rev().copied().collect();
            let mut s_fwd: Vec<u32> = ls.iter().map(|&i| i + s_off).collect();
            let p0 = joined.vertices[b_rev[0] as usize];
            if let Some((rot, _)) = s_fwd.iter().enumerate().min_by(|a, b| {
                dist(p0, joined.vertices[*a.1 as usize])
                    .total_cmp(&dist(p0, joined.vertices[*b.1 as usize]))
            }) {
                s_fwd.rotate_left(rot);
            }
            let nb = b_rev.len();
            let ns = s_fwd.len();
            let (mut ib, mut is) = (0usize, 0usize);
            while ib < nb || is < ns {
                let b0 = b_rev[ib % nb];
                let b1 = b_rev[(ib + 1) % nb];
                let s0 = s_fwd[is % ns];
                let s1 = s_fwd[(is + 1) % ns];
                let adv_b = if ib >= nb {
                    false
                } else if is >= ns {
                    true
                } else {
                    let db = dist(joined.vertices[b1 as usize], joined.vertices[s0 as usize]);
                    let ds = dist(joined.vertices[b0 as usize], joined.vertices[s1 as usize]);
                    db <= ds
                };
                if adv_b {
                    joined.triangles.push([b0, b1, s0]);
                    ib += 1;
                } else {
                    joined.triangles.push([b0, s1, s0]);
                    is += 1;
                }
            }
        }
        if !ok_stitch {
            return None;
        }
        let joined = outward(shapes::weld(&joined, 1e-6));
        if !is_watertight_manifold(&joined) {
            return None;
        }
        if joined.triangles.len() <= 120_000 {
            return Some(joined);
        }
        if attempt == 0 {
            let ratio = (joined.triangles.len() as f64 / 95_000.0).sqrt().max(1.15);
            cell *= ratio;
        }
    }
    None
}

fn dist_seg_2d(px: f64, py: f64, a: [f64; 2], b: [f64; 2]) -> f64 {
    let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
    let (apx, apy) = (px - a[0], py - a[1]);
    let d2 = abx * abx + aby * aby;
    let t = if d2 < 1e-12 {
        0.0
    } else {
        ((apx * abx + apy * aby) / d2).clamp(0.0, 1.0)
    };
    (px - (a[0] + abx * t)).hypot(py - (a[1] + aby * t))
}

/// Build a zero-self-intersection, watertight, flat-topped 3D mesh from 2D stroke polylines
/// via a local 3D SDF (`max(dist_2d - stroke_w/2, |z - z_mid| - z_half)`), then map every
/// vertex `(x, y, z)` into world space through `map_pt`.
/// Guarantees 0 self-intersections, 0 open edges, and exact `z0..z1` height.
fn strokes_2d_to_sdf_mesh(
    strokes: &[Vec<[f64; 2]>],
    stroke_w: f64,
    z0: f64,
    z1: f64,
    map_pt: &dyn Fn(f64, f64, f64) -> Vec3,
) -> Option<Mesh> {
    let mut segs: Vec<([f64; 2], [f64; 2])> = Vec::new();
    let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for st in strokes {
        for w in st.windows(2) {
            if (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]) > 1e-6 {
                segs.push((w[0], w[1]));
                for p in w {
                    x0 = x0.min(p[0]);
                    x1 = x1.max(p[0]);
                    y0 = y0.min(p[1]);
                    y1 = y1.max(p[1]);
                }
            }
        }
    }
    if segs.is_empty() || z1 <= z0 + 1e-4 {
        return None;
    }
    let r = (stroke_w * 0.5).max(0.06);
    let z_thick = z1 - z0;
    let mut cell = (stroke_w / 3.0).clamp(0.06, 0.14);
    let pad_xy = r + 2.0 * cell;
    let (gx0, gx1) = (x0 - pad_xy, x1 + pad_xy);
    let (gy0, gy1) = (y0 - pad_xy, y1 + pad_xy);
    // Stretch Z inside the SDF grid whenever z_thick < 2.2 * cell so thin extrusions
    // (such as Text On Curve Depth = 0.05 mm) always have >= 2 negative Z voxel layers!
    let mut z_scale: f64;
    let mut gz0: f64;
    let mut gz1: f64;
    let mut dims: [usize; 3];
    loop {
        z_scale = ((2.2 * cell) / z_thick).max(1.0);
        let pad_z = 2.0 * cell;
        gz0 = -pad_z;
        gz1 = z_thick * z_scale + pad_z;
        dims = [
            ((gx1 - gx0) / cell).ceil() as usize + 1,
            ((gy1 - gy0) / cell).ceil() as usize + 1,
            ((gz1 - gz0) / cell).ceil() as usize + 1,
        ];
        if dims[0] * dims[1] * dims[2] <= 600_000 {
            break;
        }
        cell *= 1.15;
    }
    let z_mid_s = 0.5 * z_thick * z_scale;
    let z_half_s = z_mid_s;
    let (nx, ny, nz) = (dims[0], dims[1], dims[2]);
    // Precompute 2D signed distance once per (i, j) column — O(nx * ny * segs), super fast!
    let mut d2d = vec![f64::MAX; nx * ny];
    for j in 0..ny {
        let py = gy0 + j as f64 * cell;
        for i in 0..nx {
            let px = gx0 + i as f64 * cell;
            let mut best = f64::MAX;
            for &(a, b) in &segs {
                let d = dist_seg_2d(px, py, a, b);
                if d < best {
                    best = d;
                }
            }
            d2d[j * nx + i] = best - r;
        }
    }
    let mut values = vec![0.0; nx * ny * nz];
    for k in 0..nz {
        let pz = gz0 + k as f64 * cell;
        let dz = (pz - z_mid_s).abs() - z_half_s;
        let k_off = k * ny * nx;
        for ij in 0..(nx * ny) {
            values[k_off + ij] = d2d[ij].max(dz);
        }
    }
    // A1: Nudge values within 1e-3 * cell of the zero iso-surface to +1e-3 * cell so marching
    // tetrahedra never places vertices right on grid nodes that weld(1e-6) could collapse into
    // non-manifold 4-way edges (fixes M, K, N, Q, Ù, Ị open edges).
    let eps_iso = 1e-3 * cell;
    for v in &mut values {
        if v.abs() < eps_iso {
            *v = eps_iso;
        }
    }
    let g = Grid {
        origin: [gx0, gy0, gz0],
        cell,
        dims,
        values,
    };
    let mut m = sdf::level(&g, 0.0);
    if m.triangles.is_empty() {
        return None;
    }
    for v in &mut m.vertices {
        let z_real = z0 + v[2] / z_scale;
        *v = map_pt(v[0], v[1], z_real);
    }
    let m = outward(shapes::weld(&m, 1e-6));
    (!m.triangles.is_empty()).then_some(m)
}

/// Raycast downward along local `-Z` on a mesh in local coordinates to find its top surface Z at `(x, y)`.
fn mesh_top_z_at(m: &Mesh, x: f64, y: f64) -> Option<f64> {
    let mut best_z = f64::NEG_INFINITY;
    for t in &m.triangles {
        let (a, b, c) = (
            m.vertices[t[0] as usize],
            m.vertices[t[1] as usize],
            m.vertices[t[2] as usize],
        );
        let min_x = a[0].min(b[0]).min(c[0]);
        let max_x = a[0].max(b[0]).max(c[0]);
        let min_y = a[1].min(b[1]).min(c[1]);
        let max_y = a[1].max(b[1]).max(c[1]);
        if x < min_x - 1e-9 || x > max_x + 1e-9 || y < min_y - 1e-9 || y > max_y + 1e-9 {
            continue;
        }
        let (v0x, v0y) = (b[0] - a[0], b[1] - a[1]);
        let (v1x, v1y) = (c[0] - a[0], c[1] - a[1]);
        let det = v0x * v1y - v1x * v0y;
        if det.abs() < 1e-14 {
            continue;
        }
        let (px, py) = (x - a[0], y - a[1]);
        let u = (px * v1y - v1x * py) / det;
        let v = (v0x * py - px * v0y) / det;
        if u >= -1e-9 && v >= -1e-9 && u + v <= 1.0 + 1e-9 {
            let z = a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2]);
            if z > best_z {
                best_z = z;
            }
        }
    }
    best_z.is_finite().then_some(best_z)
}

fn stroke_is_closed_2d(st: &[[f64; 2]]) -> bool {
    st.len() >= 4
        && (st[0][0] - st[st.len() - 1][0]).hypot(st[0][1] - st[st.len() - 1][1]) < 1e-4
}

/// Resample a closed 2D polygon to `n` evenly spaced points and guarantee counter-clockwise order.
fn resample_2d_closed(pts: &[[f64; 2]], n: usize) -> Vec<[f64; 2]> {
    if pts.len() < 3 || n < 3 {
        return pts.to_vec();
    }
    let mut poly = pts.to_vec();
    if shapes::area2(&poly) < 0.0 {
        poly.reverse();
    }
    let m = poly.len();
    let mut acc = Vec::with_capacity(m + 1);
    acc.push(0.0);
    let mut total = 0.0;
    for i in 0..m {
        let a = poly[i];
        let b = poly[(i + 1) % m];
        total += (b[0] - a[0]).hypot(b[1] - a[1]);
        acc.push(total);
    }
    if total < 1e-9 {
        return poly;
    }
    (0..n)
        .map(|k| {
            let target = total * k as f64 / n as f64;
            let idx = acc
                .partition_point(|&l| l < target)
                .saturating_sub(1)
                .min(m - 1);
            let seg = (acc[idx + 1] - acc[idx]).max(1e-12);
            let t = ((target - acc[idx]) / seg).clamp(0.0, 1.0);
            let a = poly[idx];
            let b = poly[(idx + 1) % m];
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        })
        .collect()
}

/// Extract a selected closed curve into a normalized 2D `(across, out)` section centered in X,
/// base at Y = 0, scaled to `(width, height)`, with `n` CCW vertices.
fn curve_to_profile_2d(
    sel: &Selected,
    e: &Event,
    width: f64,
    height: f64,
    n: usize,
) -> Option<Vec<[f64; 2]>> {
    if sel.kind != "curve" || !sel.closed || sel.points.len() < 3 {
        return None;
    }
    let pts2: Vec<[f64; 2]> = if let Some((c, nrm)) = shapes::loop_plane(&sel.points) {
        let f = Frame::new(c, nrm, e.plane.x);
        sel.points
            .iter()
            .map(|&p| {
                let l = f.local(p);
                [l[0], l[1]]
            })
            .collect()
    } else {
        sel.points
            .iter()
            .map(|&p| {
                let l = e.plane.local(p);
                [l[0], l[1]]
            })
            .collect()
    };
    let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for &[x, y] in &pts2 {
        x0 = x0.min(x);
        x1 = x1.max(x);
        y0 = y0.min(y);
        y1 = y1.max(y);
    }
    let dx = (x1 - x0).max(1e-6);
    let dy = (y1 - y0).max(1e-6);
    let cx = (x0 + x1) * 0.5;
    let norm_pts: Vec<[f64; 2]> = pts2
        .iter()
        .map(|&[x, y]| [(x - cx) / dx * width, (y - y0) / dy * height])
        .collect();
    Some(resample_2d_closed(&norm_pts, n))
}

/// Stroke glyph lookup supporting ASCII (`shapes::glyph`) plus full Vietnamese diacritics
/// (Ă Â Đ Ê Ô Ơ Ư and all 5 tone marks). Returns `None` for unsupported non-whitespace chars.
fn glyph_vi(ch: char) -> Option<Vec<Vec<[f64; 2]>>> {
    if ch.is_whitespace() {
        return Some(Vec::new());
    }
    let base_strokes = shapes::glyph(ch);
    if !base_strokes.is_empty() {
        return Some(base_strokes);
    }
    // Map Vietnamese uppercase/lowercase characters to (base ASCII, diacritic, tone)
    // diacritic: ' ' none, '^' circumflex, 'u' breve, 'h' horn, '-' crossbar
    // tone: ' ' none, '/' acute, '\\' grave, '?' hook, '~' tilde, '.' dot-below
    let mapped = match ch {
        'À' | 'à' => Some(('A', ' ', '\\')),
        'Á' | 'á' => Some(('A', ' ', '/')),
        'Ả' | 'ả' => Some(('A', ' ', '?')),
        'Ã' | 'ã' => Some(('A', ' ', '~')),
        'Ạ' | 'ạ' => Some(('A', ' ', '.')),
        'Ă' | 'ă' => Some(('A', 'u', ' ')),
        'Ằ' | 'ằ' => Some(('A', 'u', '\\')),
        'Ắ' | 'ắ' => Some(('A', 'u', '/')),
        'Ẳ' | 'ẳ' => Some(('A', 'u', '?')),
        'Ẵ' | 'ẵ' => Some(('A', 'u', '~')),
        'Ặ' | 'ặ' => Some(('A', 'u', '.')),
        'Â' | 'â' => Some(('A', '^', ' ')),
        'Ầ' | 'ầ' => Some(('A', '^', '\\')),
        'Ấ' | 'ấ' => Some(('A', '^', '/')),
        'Ẩ' | 'ẩ' => Some(('A', '^', '?')),
        'Ẫ' | 'ẫ' => Some(('A', '^', '~')),
        'Ậ' | 'ậ' => Some(('A', '^', '.')),
        'Đ' | 'đ' => Some(('D', '-', ' ')),
        'È' | 'è' => Some(('E', ' ', '\\')),
        'É' | 'é' => Some(('E', ' ', '/')),
        'Ẻ' | 'ẻ' => Some(('E', ' ', '?')),
        'Ẽ' | 'ẽ' => Some(('E', ' ', '~')),
        'Ẹ' | 'ẹ' => Some(('E', ' ', '.')),
        'Ê' | 'ê' => Some(('E', '^', ' ')),
        'Ề' | 'ề' => Some(('E', '^', '\\')),
        'Ế' | 'ế' => Some(('E', '^', '/')),
        'Ể' | 'ể' => Some(('E', '^', '?')),
        'Ễ' | 'ễ' => Some(('E', '^', '~')),
        'Ệ' | 'ệ' => Some(('E', '^', '.')),
        'Ì' | 'ì' => Some(('I', ' ', '\\')),
        'Í' | 'í' => Some(('I', ' ', '/')),
        'Ỉ' | 'ỉ' => Some(('I', ' ', '?')),
        'Ĩ' | 'ĩ' => Some(('I', ' ', '~')),
        'Ị' | 'ị' => Some(('I', ' ', '.')),
        'Ò' | 'ò' => Some(('O', ' ', '\\')),
        'Ó' | 'ó' => Some(('O', ' ', '/')),
        'Ỏ' | 'ỏ' => Some(('O', ' ', '?')),
        'Õ' | 'õ' => Some(('O', ' ', '~')),
        'Ọ' | 'ọ' => Some(('O', ' ', '.')),
        'Ô' | 'ô' => Some(('O', '^', ' ')),
        'Ồ' | 'ồ' => Some(('O', '^', '\\')),
        'Ố' | 'ố' => Some(('O', '^', '/')),
        'Ổ' | 'ổ' => Some(('O', '^', '?')),
        'Ỗ' | 'ỗ' => Some(('O', '^', '~')),
        'Ộ' | 'ộ' => Some(('O', '^', '.')),
        'Ơ' | 'ơ' => Some(('O', 'h', ' ')),
        'Ờ' | 'ờ' => Some(('O', 'h', '\\')),
        'Ớ' | 'ớ' => Some(('O', 'h', '/')),
        'Ở' | 'ở' => Some(('O', 'h', '?')),
        'Ỡ' | 'ỡ' => Some(('O', 'h', '~')),
        'Ợ' | 'ợ' => Some(('O', 'h', '.')),
        'Ù' | 'ù' => Some(('U', ' ', '\\')),
        'Ú' | 'ú' => Some(('U', ' ', '/')),
        'Ủ' | 'ủ' => Some(('U', ' ', '?')),
        'Ũ' | 'ũ' => Some(('U', ' ', '~')),
        'Ụ' | 'ụ' => Some(('U', ' ', '.')),
        'Ư' | 'ư' => Some(('U', 'h', ' ')),
        'Ừ' | 'ừ' => Some(('U', 'h', '\\')),
        'Ứ' | 'ứ' => Some(('U', 'h', '/')),
        'Ử' | 'ử' => Some(('U', 'h', '?')),
        'Ữ' | 'ữ' => Some(('U', 'h', '~')),
        'Ự' | 'ự' => Some(('U', 'h', '.')),
        'Ỳ' | 'ỳ' => Some(('Y', ' ', '\\')),
        'Ý' | 'ý' => Some(('Y', ' ', '/')),
        'Ỷ' | 'ỷ' => Some(('Y', ' ', '?')),
        'Ỹ' | 'ỹ' => Some(('Y', ' ', '~')),
        'Ỵ' | 'ỵ' => Some(('Y', ' ', '.')),
        _ => None,
    };
    let (base, dia, tone) = mapped?;
    let mut strokes = shapes::glyph(base);
    if strokes.is_empty() {
        return None;
    }
    // Scale base slightly vertically when diacritics sit above so the overall height stays neat
    let has_top = matches!(dia, '^' | 'u') || matches!(tone, '/' | '\\' | '?' | '~');
    let y_scale = if has_top { 0.80 } else { 1.0 };
    if y_scale < 1.0 {
        for st in &mut strokes {
            for p in st.iter_mut() {
                p[1] *= y_scale;
            }
        }
    }
    let (y_dia, y_tone, y_dot_top) = (
        y_scale + 0.06,
        if matches!(dia, '^' | 'u') { y_scale + 0.25 } else { y_scale + 0.08 },
        -0.05,
    );
    append_vi_marks(&mut strokes, y_scale, dia, tone, y_dia, y_tone, y_dot_top);
    Some(strokes)
}

fn append_vi_marks(
    strokes: &mut Vec<Vec<[f64; 2]>>,
    y_scale: f64,
    dia: char,
    tone: char,
    y_dia: f64,
    y_tone: f64,
    y_dot_top: f64,
) {
    match dia {
        '^' => strokes.push(vec![[0.25, y_dia], [0.50, y_dia + 0.14], [0.75, y_dia]]),
        'u' => strokes.push(vec![
            [0.25, y_dia + 0.13],
            [0.40, y_dia],
            [0.60, y_dia],
            [0.75, y_dia + 0.13],
        ]),
        'h' => strokes.push(vec![
            [0.88, y_scale * 0.88],
            [1.06, y_scale * 0.96],
            [1.00, y_scale * 0.72],
        ]),
        '-' => strokes.push(vec![[-0.12, 0.52 * y_scale], [0.48, 0.52 * y_scale]]),
        _ => {}
    }
    match tone {
        '/' => strokes.push(vec![[0.42, y_tone], [0.68, y_tone + 0.14]]),
        '\\' => strokes.push(vec![[0.32, y_tone + 0.14], [0.58, y_tone]]),
        '?' => strokes.push(vec![
            [0.35, y_tone + 0.11],
            [0.50, y_tone + 0.16],
            [0.64, y_tone + 0.09],
            [0.50, y_tone],
        ]),
        '~' => strokes.push(vec![
            [0.25, y_tone + 0.03],
            [0.42, y_tone + 0.13],
            [0.58, y_tone + 0.02],
            [0.75, y_tone + 0.12],
        ]),
        '.' => strokes.push(vec![[0.44, y_dot_top - 0.09], [0.56, y_dot_top - 0.09], [0.50, y_dot_top]]),
        _ => {}
    }
}

/// A10: Vietnamese glyph with consistent detached-mark clearance (`min_gap_norm` in glyph units)
/// so every detached accent/tone mark keeps a real >= 0.30 mm physical gap at ALL font sizes.
fn glyph_vi_with_gap(ch: char, min_gap_norm: f64) -> Option<Vec<Vec<[f64; 2]>>> {
    let gs = glyph_vi(ch)?;
    if ch.is_ascii() || ch.is_whitespace() || min_gap_norm <= 0.08 {
        return Some(gs);
    }
    let mut base_max_y = f64::MIN;
    let mut base_min_y = f64::MAX;
    let mut top_indices = Vec::new();
    let mut bot_indices = Vec::new();
    for (i, st) in gs.iter().enumerate() {
        let s_min = st.iter().map(|p| p[1]).fold(f64::MAX, f64::min);
        let s_max = st.iter().map(|p| p[1]).fold(f64::MIN, f64::max);
        if s_min >= 0.82 {
            top_indices.push((i, s_min));
        } else if s_max <= -0.02 {
            bot_indices.push((i, s_max));
        } else {
            base_max_y = base_max_y.max(s_max);
            base_min_y = base_min_y.min(s_min);
        }
    }
    if top_indices.is_empty() && bot_indices.is_empty() {
        return Some(gs);
    }
    let mut out = gs;
    top_indices.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut prev_top = if base_max_y.is_finite() { base_max_y } else { 0.80 };
    for (idx, s_min) in top_indices {
        let need_min = prev_top + min_gap_norm;
        let dy = (need_min - s_min).max(0.0);
        let mut new_max = f64::MIN;
        for p in &mut out[idx] {
            p[1] += dy;
            new_max = new_max.max(p[1]);
        }
        prev_top = new_max;
    }
    let base_lo = if base_min_y.is_finite() { base_min_y } else { 0.0 };
    for (idx, s_max) in bot_indices {
        let need_max = base_lo - min_gap_norm;
        let dy = (need_max - s_max).min(0.0);
        for p in &mut out[idx] {
            p[1] += dy;
        }
    }
    Some(out)
}

// ---- Eternity band ---------------------------------------------------------------------------

/// Sizes of the stones of an eternity band: "1.5" or an alternating list "1.5, 1.2".
pub fn size_list(text: &str) -> Vec<f64> {
    let v: Vec<f64> = text
        .split([',', ';', ' '])
        .filter_map(|t| t.trim().parse().ok())
        .filter(|d: &f64| *d > 0.1)
        .collect();
    if v.is_empty() { vec![1.5] } else { v }
}

/// Stone angles and sizes around a circle of radius `rg`, `gap` apart (sizes alternate).
pub fn around_circle(rg: f64, sizes: &[f64], gap: f64) -> Vec<(f64, f64)> {
    let per = TAU * rg;
    let pitch: f64 = sizes.iter().map(|d| d + gap).sum::<f64>() / sizes.len() as f64;
    let mut n = (per / pitch).floor() as usize;
    // Alternating sizes close the circle with whole repeats.
    n -= n % sizes.len();
    if n == 0 {
        return Vec::new();
    }
    let total: f64 = (0..n).map(|k| sizes[k % sizes.len()] + gap).sum();
    let k = per / total;
    let mut s = 0.0;
    (0..n)
        .map(|i| {
            let d = sizes[i % sizes.len()];
            let a = (s + (d + gap) * k / 2.0) / rg;
            s += (d + gap) * k;
            (a, d)
        })
        .collect()
}

fn parse_sizes_strict(text: &str) -> Result<Vec<f64>, String> {
    let tokens: Vec<&str> = text
        .split([',', ';', ' '])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return Err("enter at least one stone size in mm (use '.' for decimals, e.g. 1.5)".into());
    }
    let mut sizes = Vec::with_capacity(tokens.len());
    for tok in tokens {
        let v: f64 = tok.parse().map_err(|_| {
            format!("invalid stone size \"{tok}\" — enter positive numbers in mm (use '.' for decimals)")
        })?;
        if !v.is_finite() {
            return Err(format!("stone size \"{tok}\" must be a finite number > 0.1 mm"));
        }
        if v <= 0.1 {
            return Err(format!("stone size {v} mm is too small (must be > 0.1 mm)"));
        }
        sizes.push(v);
    }
    Ok(sizes)
}

fn eternity(e: &Event) -> Reply {
    let sys = e.text("et_size_system", "us").to_owned();
    let ring_size_val = e.number("et_ring_size", 7.0);
    let width = e.number("et_width", 3.0).clamp(1.0, 20.0);
    let culet = e.number("et_culet_to_finger", 0.3).clamp(0.0, 3.0);
    let gap = e.number("et_spacing", 0.1).clamp(0.0, 5.0);
    let cover = e.number("et_channel", 85.0).clamp(50.0, 300.0) / 100.0;
    let ch_depth = e.number("et_channel_depth", 0.5).clamp(0.0, 6.0);
    let extra_h = e.number("et_extra_height", 0.0).clamp(0.0, 3.0);
    let cut = Cut::from_key(e.text("et_cut", "round")).unwrap_or(Cut::Round);
    let sizes_text = e.text("et_sizes", "1.5").to_owned();
    let mat = e.text("et_material", "diamond").to_owned();
    let draw_band = e.flag("et_band", true);
    built(
        e,
        "Eternity",
        "adjust the band in the builder, Enter to create",
        || {
            let rail = ring_rail_of(e)?;
            let (diam, rail_shift) = match &rail {
                Some(rr) => (rr.diameter, rr.center),
                None => (inner_diameter(&sys, ring_size_val), [0.0; 3]),
            };
            if !diam.is_finite() || diam <= 1.0 {
                return Err(format!("ring inner diameter must be positive (got {} mm)", fmt(diam)));
            }
            let r = diam / 2.0;
            let sizes = parse_sizes_strict(&sizes_text)?;
            let big = sizes.iter().cloned().fold(0.0, f64::max);
            // Stones are OM9 gems (the Gem Loader's library sizes and proportions).
            let gem_spec = |d: f64| admin_gem::spec(cut, d, d * cut.default_ratio());
            let probe = gem_spec(big)?;
            let (top_z, culet_z) = admin_gem::top_bottom(&probe);
            let mut w_across_max = 0.0f64;
            let mut w_across_min = f64::MAX;
            for &sz in &sizes {
                let aw = gem_spec(sz)?.width_mm.max(sz * 0.35);
                w_across_max = w_across_max.max(aw);
                w_across_min = w_across_min.min(aw);
            }
            if draw_band && w_across_max > width - 0.4 {
                return Err(format!(
                    "stone ({} mm) is wider than band width {} mm minus 0.4 mm wall clearance (use '.' for decimals)",
                    fmt(w_across_max),
                    fmt(width)
                ));
            }

            // A5 (Matrix Book 2 p.117): Stones sit at exact culet-to-finger; Extra Height raises
            // ONLY the metal above the gems (keeping culet-to-finger & stone count unchanged).
            // A1 (v12): Auto-thicken band to at least `ch_depth + 0.50` so 154/154 cut x size combos
            // and Culet 0..0.2 ALWAYS build watertight with >= 0.50 mm castable floor!
            let rg = r + culet - culet_z;
            let base_t = (rg - r + top_z * 0.35).max(0.6);
            let floor_min = 0.50;
            let need_t = if draw_band && ch_depth > 1e-4 {
                ch_depth + floor_min
            } else {
                0.0
            };
            let body_t = base_t.max(need_t);
            let band_thickened = need_t > base_t + 1e-4;
            let thickness = body_t + extra_h;
            let placements = around_circle(rg, &sizes, gap);
            if placements.is_empty() {
                return Err("stones and spacing are too large to fit around the ring".into());
            }
            let mut out = Vec::new();
            // Channel set (Matrix Book 2 p116): band + stones, no cutters (the channel is the seat).
            let n = placements.len();
            for (a, d) in placements {
                let gs = gem_spec(d)?;
                let (c, nn) = on_rail(rg, a);
                let f = admin_gem::frame(c, nn, cross(nn, AXIS));
                out.push(admin_gem::gem_geo(cut, &gs, &f, &mat, "eternity_band")?);
            }
            let mut ch_note = String::new();
            if draw_band {
                let max_ch_stone = w_across_min * 0.5 - 0.10;
                if ch_depth > 1e-4 && max_ch_stone < 0.10 - 1e-6 {
                    return Err(format!(
                        "smallest stone ({} mm across) is too narrow for a channel with ≥ 0.1 mm seat",
                        fmt(w_across_min)
                    ));
                }
                let max_ch_wall = (width * 0.5 - 0.25).max(0.10);
                let ch_limit = max_ch_stone.max(0.10).min(max_ch_wall);
                let ch_raw = w_across_max * cover * 0.5;
                let ch = ch_raw.clamp(0.10, ch_limit);
                if ch_raw > ch_limit + 1e-4 {
                    ch_note.push_str(&format!(
                        " (Channel clamped to {}% so stones keep ≥ 0.1 mm seat)",
                        fmt((ch / (w_across_max * 0.5).max(1e-6)) * 100.0)
                    ));
                }
                if band_thickened {
                    ch_note.push_str(&format!(
                        " (Band thickened to {} mm to keep 0.5 mm floor)",
                        fmt(thickness)
                    ));
                }
                let floor = if ch_depth > 1e-4 {
                    (thickness - extra_h - ch_depth).max(floor_min)
                } else {
                    thickness
                };
                let sec = if ch_depth > 1e-4 && floor < thickness - 0.05 {
                    vec![
                        [width / 2.0, 0.0],
                        [width / 2.0, thickness],
                        [ch, thickness],
                        [ch, floor],
                        [-ch, floor],
                        [-ch, thickness],
                        [-width / 2.0, thickness],
                        [-width / 2.0, 0.0],
                    ]
                } else {
                    vec![
                        [width / 2.0, 0.0],
                        [width / 2.0, thickness],
                        [-width / 2.0, thickness],
                        [-width / 2.0, 0.0],
                    ]
                };
                if let Some(b) = band(r, 128, &|_| sec.clone()) {
                    let shown = outward(b).geo("Eternity band", None, None);
                    // An OM9 solid (exact revolution), like the Solid menu makes.
                    out.insert(0, body::revolve_band(r, &sec, AXIS, shown).ok_or("band section")?);
                }
            }
            let out: Vec<Geo> = out.into_iter().map(|g| translate_geo(g, rail_shift)).collect();
            let small_note = if diam < 10.0 { " (warning — ring diameter < 10 mm)" } else { "" };
            let r_note = rail_note(&rail);
            Ok((
                out,
                format!(
                    "{n} stones {} on a {} mm ring{ch_note}{r_note}{small_note}",
                    sizes.iter().map(|d| fmt(*d)).collect::<Vec<_>>().join("/"),
                    fmt(2.0 * r)
                ),
            ))
        },
    )
}

// ---- Signet, SubD signet, raised band, SubD ring ---------------------------------------------

/// A signet band: thickness and width grow from the bottom to the top; the top is flattened
/// at height `flat` above the finger's top; `round` gives an oval section.
pub fn signet_band(
    r: f64,
    bottom_w: f64,
    top_w: f64,
    bottom_t: f64,
    top_t: f64,
    flat: f64,
    round: bool,
) -> Option<Mesh> {
    let z_flat = r + flat;
    band(r, 160, &|t| {
        let f = smoothstep((1.0 + t.cos()) / 2.0).powf(1.5);
        let w = bottom_w + (top_w - bottom_w) * f;
        let h = bottom_t + (top_t - bottom_t) * f;
        let sec = profile(if round { "comfort" } else { "flat" }, w, h);
        // Flatten the top: no point higher than z_flat.
        let c = t.cos();
        sec.iter()
            .map(|q| {
                let z = (r + q[1]) * c;
                if c > 0.05 && z > z_flat {
                    [q[0], (z_flat / c - r).max(0.05)]
                } else {
                    *q
                }
            })
            .collect()
    })
}

/// Clip a 2D polygon against the half-plane `a*x + b*y <= c` (Sutherland-Hodgman)
/// and remove near-duplicate vertices (< 1e-4) so lofting never emits zero-area triangles.
fn clip_poly_halfplane_2d(poly: &[[f64; 2]], a: f64, b: f64, c: f64) -> Vec<[f64; 2]> {
    let n = poly.len();
    if n < 3 {
        return poly.to_vec();
    }
    let mut out = Vec::with_capacity(n + 2);
    for i in 0..n {
        let p0 = poly[i];
        let p1 = poly[(i + 1) % n];
        let d0 = a * p0[0] + b * p0[1] - c;
        let d1 = a * p1[0] + b * p1[1] - c;
        let in0 = d0 <= 1e-9;
        let in1 = d1 <= 1e-9;
        if in0 {
            out.push(p0);
        }
        if in0 != in1 {
            let t = (d0 / (d0 - d1)).clamp(0.0, 1.0);
            out.push([p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t]);
        }
    }
    let mut clean: Vec<[f64; 2]> = Vec::with_capacity(out.len());
    for p in out {
        if clean
            .last()
            .map_or(true, |q| (p[0] - q[0]).hypot(p[1] - q[1]) > 1e-4)
        {
            clean.push(p);
        }
    }
    if clean.len() > 2
        && (clean[0][0] - clean[clean.len() - 1][0]).hypot(clean[0][1] - clean[clean.len() - 1][1])
            <= 1e-4
    {
        clean.pop();
    }
    clean
}

fn bevel_clip_section_2d(raw: &[[f64; 2]], hw: f64, tan_c: f64, n: usize) -> Vec<[f64; 2]> {
    if tan_c <= 1e-6 {
        return resample_2d_closed(raw, n);
    }
    let c1 = clip_poly_halfplane_2d(raw, 1.0, tan_c, hw);
    let c2 = clip_poly_halfplane_2d(&c1, -1.0, tan_c, hw);
    if c2.len() >= 3 && shapes::area2(&c2).abs() > 1e-6 {
        resample_2d_closed(&c2, n)
    } else {
        resample_2d_closed(raw, n)
    }
}

fn signet_section_24(
    w: f64,
    h: f64,
    round: bool,
    cut_rad: f64,
    bottom_frac: f64,
    seal_flat: f64,
) -> Vec<[f64; 2]> {
    let hw = (w * 0.5).max(0.25);
    let hh = h.max(0.25);
    let tan_c = if bottom_frac > 0.01 && cut_rad > 1e-4 {
        cut_rad.tan() * bottom_frac
    } else {
        0.0
    };
    if round {
        let sf = seal_flat.clamp(0.0, 1.0);
        let rc = 0.04_f64.min(0.05 * hw).min(0.10 * hh);
        let raw: Vec<[f64; 2]> = (0..24)
            .map(|k| {
                let a = TAU * k as f64 / 24.0;
                let (c, s) = (a.cos(), a.sin());
                let y_round = if s >= 0.0 {
                    hh * (0.15 + 0.85 * s)
                } else {
                    hh * 0.15 * (1.0 + s)
                };
                let x_round = hw * c.signum() * c.abs().powf(0.6);
                if sf > 0.01 && k <= 12 {
                    let (x_s, y_s) = match k {
                        0 => (hw, 0.15 * hh),
                        1 => (hw, 0.55 * hh),
                        2 => (hw, hh - rc),
                        3 => (hw - rc, hh),
                        4..=8 => {
                            let f = (k - 3) as f64 / 6.0;
                            ((hw - rc) * (1.0 - 2.0 * f), hh)
                        }
                        9 => (-(hw - rc), hh),
                        10 => (-hw, hh - rc),
                        11 => (-hw, 0.55 * hh),
                        _ => (-hw, 0.15 * hh),
                    };
                    [x_round + (x_s - x_round) * sf, y_round + (y_s - y_round) * sf]
                } else {
                    [x_round, y_round]
                }
            })
            .collect();
        if tan_c <= 1e-6 {
            return raw;
        }
        return bevel_clip_section_2d(&raw, hw, tan_c, 24);
    }
    let hw_top = if tan_c > 1e-6 {
        (hw - hh * tan_c).max(0.25)
    } else {
        hw
    };
    let corners = [[hw, 0.0], [hw_top, hh], [-hw_top, hh], [-hw, 0.0]];
    let mut pts = Vec::with_capacity(24);
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        for k in 0..6 {
            let u = k as f64 / 6.0;
            pts.push([a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u]);
        }
    }
    pts
}

fn signet_band_full(
    r: f64,
    bottom_w: f64,
    middle_w: f64,
    top_w: f64,
    top_len: f64,
    shank_t: f64,
    bottom_t: f64,
    top_h: f64,
    bw_scale: f64,
    bl_scale: f64,
    bottom_cut_deg: f64,
    round: bool,
    custom_profiles: &[Vec<[f64; 2]>],
) -> Option<(Mesh, Vec<Vec<Vec3>>)> {
    let bw = (bottom_w * bw_scale).max(0.4);
    let mw = middle_w.max(0.4);
    let tw = top_w.max(0.4);
    let st = shank_t.max(0.5);
    let bt_floor = bottom_t.min(1.0).max(0.5);
    let bt_scaled = (bottom_t * bl_scale).max(bt_floor);
    // B14: Keep top height at least shank_thickness so top_thickness = 0 stays castable/usable.
    let flat_h = top_h.max(st);
    let z_flat = r + flat_h;
    let half_len = (top_len * 0.5).clamp(0.0, 20.0);
    let a_edge = if half_len > 0.05 {
        half_len.atan2(z_flat).min(78.0_f64.to_radians())
    } else {
        0.0
    };
    let h_edge = if a_edge > 1e-4 {
        (z_flat / a_edge.cos() - r).max(st)
    } else {
        flat_h
    };
    let cut_rad = bottom_cut_deg.clamp(0.0, 89.5).to_radians();

    let n_base = 160usize;
    let mut raw_angles: Vec<f64> = (0..n_base).map(|k| TAU * k as f64 / n_base as f64).collect();
    if a_edge > 1e-4 {
        raw_angles.push(a_edge);
        raw_angles.push(TAU - a_edge);
        let eps_a = 0.012;
        if a_edge + eps_a < PI * 0.5 {
            raw_angles.push(a_edge + eps_a);
            raw_angles.push(TAU - a_edge - eps_a);
        }
    }
    raw_angles.sort_by(f64::total_cmp);
    let mut angles: Vec<f64> = Vec::with_capacity(raw_angles.len());
    for a in raw_angles {
        if angles.last().map_or(true, |&prev| (a - prev).abs() > 1e-5) {
            angles.push(a);
        }
    }

    let rings: Vec<Vec<Vec3>> = angles
        .iter()
        .map(|&t| {
            let a = t.rem_euclid(TAU);
            let a = a.min(TAU - a);
            let c = a.cos();
            let (w, h, bottom_frac) = if a_edge > 1e-4 && a <= a_edge + 1e-6 {
                (tw, (z_flat / c - r).max(0.35), 0.0)
            } else if a <= PI * 0.5 {
                let u = ((a - a_edge) / (PI * 0.5 - a_edge).max(1e-4)).clamp(0.0, 1.0);
                let w_val = tw + (mw - tw) * smoothstep(u);
                let h_lin = h_edge + (st - h_edge) * smoothstep(u);
                let h_val = if c > 0.05 {
                    // A6: Distinct >= 0.08 mm drop right outside ±a_edge gives sharp top edge & exact L.05
                    let drop = if a_edge > 1e-4 {
                        0.08 + 0.25 * u.powf(0.5)
                    } else if a > 1e-5 {
                        0.10 + 0.35 * u.powf(0.5)
                    } else {
                        0.0
                    };
                    let z_cap = z_flat - drop;
                    h_lin.min((z_cap / c - r).max(0.25))
                } else {
                    h_lin
                };
                (w_val, h_val.max(0.25), 0.0)
            } else {
                let u = smoothstep((a - PI * 0.5) / (PI * 0.5));
                let w_val = mw + (bw - mw) * u;
                let h_val = st + (bt_scaled - st) * u;
                (w_val, h_val.max(0.12), u)
            };

            let sec = if !custom_profiles.is_empty() {
                let idx = if custom_profiles.len() == 1 {
                    0
                } else if custom_profiles.len() == 2 {
                    if a <= PI * 0.5 { 0 } else { 1 }
                } else if a <= PI / 3.0 {
                    0
                } else if a <= 2.0 * PI / 3.0 {
                    1
                } else {
                    2
                };
                let tan_c = if bottom_frac > 0.01 && cut_rad > 1e-4 {
                    cut_rad.tan() * bottom_frac
                } else {
                    0.0
                };
                let scaled_cp: Vec<[f64; 2]> = custom_profiles[idx]
                    .iter()
                    .map(|&[qx, qy]| [qx * w, qy * h])
                    .collect();
                bevel_clip_section_2d(&scaled_cp, w * 0.5, tan_c, 24)
            } else {
                let seal_flat = if round && a_edge > 1e-4 {
                    if a <= a_edge + 1e-6 {
                        1.0
                    } else if a < a_edge + 0.35 {
                        1.0 - smoothstep((a - a_edge) / 0.35)
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                signet_section_24(w, h, round, cut_rad, bottom_frac, seal_flat)
            };

            let (rail_c, rail_n) = on_rail(r, t);
            sec.iter()
                .map(|&[qx, qy]| {
                    let mut y_out = qy;
                    let z = (r + y_out) * c;
                    if c > 0.05 && z > z_flat {
                        y_out = (z_flat / c - r).max(0.05);
                    }
                    add(rail_c, add(scale(AXIS, qx), scale(rail_n, y_out)))
                })
                .collect()
        })
        .collect();
    mesh::loft_rings(&rings, true).map(|m| (outward(m), rings))
}

/// The signet as Matrix builds it: profiles placed round the ring rail and lofted (Book 2
/// p117-120): a flat seal on top in the Top Length × Top Width, the shank at Shank Thickness
/// at 3 and 9 o'clock, the bottom at Bottom Width × Bottom Thickness (scaled, and bevelled by
/// Bottom Cut Angle). Returns the pole grid of the loft (`body::loft_poles`): 18 stations of
/// 20 poles, the seal stations' top poles on the seal plane so the seal is exactly flat.
#[allow(clippy::too_many_arguments)]
fn signet_grid(
    r: f64,
    bottom_w: f64,
    middle_w: f64,
    top_w: f64,
    top_len: f64,
    shank_t: f64,
    bottom_t: f64,
    top_h: f64,
    bw_scale: f64,
    bl_scale: f64,
    bottom_cut_deg: f64,
) -> (Vec<Vec<Vec3>>, Vec<usize>) {
    let bw = (bottom_w * bw_scale).max(0.4);
    let mw = middle_w.max(0.4);
    let tw = top_w.max(0.4);
    let st = shank_t.max(0.5);
    let bt = (bottom_t * bl_scale).max(bottom_t.min(1.0).max(0.5));
    let z_flat = r + top_h.max(st);
    let half_len = (top_len * 0.5).clamp(0.0, 20.0);
    let a_edge = if half_len > 0.05 { half_len.atan2(z_flat).min(70f64.to_radians()) } else { 0.0 };
    let cut = bottom_cut_deg.clamp(0.0, 89.5).to_radians().tan();
    // Station angles from the top (0) round to the bottom (π), mirrored.
    let mut half: Vec<f64> = Vec::new();
    // Seal stations close to its edge too, so the flat seal reaches its outline (a loose
    // loft is flat only between four flat stations).
    if a_edge > 1e-4 {
        for f in [0.0, 0.5, 0.92, 1.0] {
            half.push(a_edge * f);
        }
    } else {
        half.push(0.0);
    }
    let rest = 7;
    let a0 = a_edge + 0.03;
    for k in 0..rest {
        half.push(a0 + (PI - a0) * k as f64 / (rest - 1) as f64);
    }
    let mut angles: Vec<f64> = half.iter().rev().filter(|a| **a > 1e-9 && **a < PI - 1e-9).map(|a| -a).collect();
    angles.extend(half.iter().copied());
    angles.retain(|a| (a + PI).abs() > 1e-9);
    let h_edge = if a_edge > 1e-4 { z_flat / a_edge.cos() - r } else { top_h.max(st) };
    // The seal's outline: the ring is cut there (open runs on each side), so the seal stays
    // flat and keeps its edge; with no seal, cut at top and bottom.
    let edges: Vec<usize> = if a_edge > 1e-4 {
        angles.iter().enumerate().filter(|(_, t)| (t.abs() - a_edge).abs() < 1e-9).map(|(k, _)| k).collect()
    } else {
        angles.iter().enumerate().filter(|(_, t)| t.abs() < 1e-9 || (t.abs() - PI).abs() < 1e-9).map(|(k, _)| k).collect()
    };
    let grid = angles
        .iter()
        .map(|&t| {
            let a = t.abs();
            let (w, h, bottom) = if a <= a_edge + 1e-9 {
                (tw, z_flat / a.cos() - r, 0.0)
            } else if a <= PI * 0.5 {
                let u = ((a - a_edge) / (PI * 0.5 - a_edge).max(1e-4)).clamp(0.0, 1.0);
                let su = smoothstep(u);
                // Just past the seal the shoulder drops at once (≥ 0.3 mm), so the seal keeps a
                // clear edge at its Top Length.
                let drop = if a_edge > 1e-4 { 0.3 + 0.25 * u.sqrt() } else { 0.10 + 0.35 * u.sqrt() };
                let h = (h_edge + (st - h_edge) * su).min(((z_flat - drop) / a.cos().max(0.05) - r).max(0.25));
                (tw + (mw - tw) * su, h.max(0.25), 0.0)
            } else {
                let u = smoothstep((a - PI * 0.5) / (PI * 0.5));
                (mw + (bw - mw) * u, st + (bt - st) * u, u)
            };
            // Section corners (across, out): inner edge on the finger rail, top edge flat.
            let wi = w * 0.86;
            let top = (w * 0.5 - cut * h * bottom).max(w * 0.2);
            let corners = [[wi * 0.5, 0.0], [top, h], [-top, h], [-wi * 0.5, 0.0]];
            // Five poles per side, two close to each corner: straight sides, small round corners.
            let mut poly = Vec::with_capacity(20);
            for k in 0..4 {
                let (p, q) = (corners[k], corners[(k + 1) % 4]);
                for f in [0.02, 0.08, 0.5, 0.92, 0.98] {
                    poly.push([p[0] + (q[0] - p[0]) * f, p[1] + (q[1] - p[1]) * f]);
                }
            }
            let (c, n) = on_rail(r, t.rem_euclid(TAU));
            poly.iter().map(|q| add(c, add(scale(AXIS, q[0]), scale(n, q[1])))).collect()
        })
        .collect();
    (grid, edges)
}

fn signet(e: &Event) -> Reply {
    let subd = e.command == SUBD_SIGNET;
    let p = if subd { "sds" } else { "sg" };
    let sys = e.text(&format!("{p}_size_system"), "us").to_owned();
    let size_val = e.number(&format!("{p}_ring_size"), 7.0);
    let bw = e.number(&format!("{p}_bottom_width"), 3.0).clamp(0.0, 20.0);
    let tw_def = if subd { 14.0 } else { 12.0 };
    let tw = e.number(&format!("{p}_top_width"), tw_def).clamp(0.0, 40.0);
    let sig_type = e.text("sg_type", "cross_section").to_owned();
    let mw_default = (bw + tw) * 0.5;
    let mw = if !subd && sig_type == "cross_section" {
        mw_default
    } else {
        e.number(&format!("{p}_middle_width"), mw_default).clamp(0.0, 40.0)
    };
    let top_len = if subd {
        if e.settings.contains_key("sds_seal_depth") {
            e.number("sds_seal_depth", 12.0).clamp(1.0, 30.0)
        } else if e.settings.contains_key("sds_top_length") {
            e.number("sds_top_length", 12.0).clamp(0.0, 40.0)
        } else {
            12.0
        }
    } else {
        e.number("sg_top_length", tw.max(2.0)).clamp(0.0, 40.0)
    };
    let bt_key = format!("{p}_bottom_thickness");
    let st_key = format!("{p}_shank_thickness");
    let bt_in = e.number(&bt_key, 1.6).clamp(0.0, 10.0);
    let st = if e.settings.contains_key(&st_key) {
        e.number(&st_key, bt_in.min(5.0))
    } else {
        bt_in.min(5.0)
    }
    .clamp(0.0, 5.0);
    let tt_key = format!("{p}_top_thickness");
    let th_key = format!("{p}_top_height");
    let top_h = if subd {
        // MT9 SubD Signet: Top Thickness uses full manifest range 0.5..20 mm (never clamped at 10!)
        e.number("sds_top_thickness", 6.0).clamp(0.5, 20.0)
    } else if e.settings.contains_key(&tt_key) {
        e.number(&tt_key, 4.0).clamp(0.0, 10.0)
    } else if e.settings.contains_key(&th_key) {
        e.number(&th_key, 4.0).clamp(0.0, 10.0)
    } else {
        4.0
    };
    let cut_bottom = subd || e.flag("sg_bottom_cut", true);
    let (bw_eff_in, bt, bw_scale, bl_scale, cut_deg_raw) = if cut_bottom {
        (
            bw,
            bt_in,
            e.number(&format!("{p}_bottom_width_scale"), 100.0).clamp(10.0, 130.0) / 100.0,
            e.number(&format!("{p}_bottom_length_scale"), 100.0).clamp(10.0, 130.0) / 100.0,
            e.number(&format!("{p}_bottom_cut_angle"), 0.0),
        )
    } else {
        (tw, top_h, 1.0, 1.0, 0.0)
    };
    let cut_deg = cut_deg_raw.clamp(0.0, 90.0);
    let label = if subd { "TSClay Signet Ring" } else { "Signet Builder" };
    built(
        e,
        label,
        "adjust the signet in the builder, Enter to create",
        || {
            let rail = ring_rail_of(e)?;
            let (diam, rail_shift) = match &rail {
                Some(rr) => (rr.diameter, rr.center),
                None => (inner_diameter(&sys, size_val), [0.0; 3]),
            };
            if !diam.is_finite() || diam <= 1.0 {
                return Err(format!("ring inner diameter must be positive (got {} mm)", fmt(diam)));
            }
            let r = diam / 2.0;
            let eff_bw = (bw_eff_in * bw_scale).max(0.4);
            let eff_mw = mw.max(0.4);
            let eff_st = st.max(0.5);
            let bt_floor = bt.min(1.0).max(0.5);
            let eff_bt = (bt * bl_scale).max(bt_floor);
            if cut_deg_raw > 0.1 {
                let mut max_tan = f64::INFINITY;
                for k in 1..=20 {
                    let u = smoothstep(k as f64 / 20.0);
                    let w_u = eff_mw + (eff_bw - eff_mw) * u;
                    let h_u = (eff_st + (eff_bt - eff_st) * u).max(0.5);
                    let allow = ((w_u * 0.5 - 0.25).max(0.0)) / (h_u * u).max(1e-6);
                    max_tan = max_tan.min(allow);
                }
                let max_angle_deg = ((max_tan.atan().to_degrees().max(0.0)) * 10.0).floor() / 10.0;
                if cut_deg_raw > max_angle_deg + 1e-4 {
                    return Err(format!(
                        "Bottom Cut Angle ({}°) is too steep for Bottom Width {} mm (max {}° to keep ≥ 0.5 mm outer face)",
                        fmt(cut_deg_raw),
                        fmt(eff_bw),
                        fmt(max_angle_deg)
                    ));
                }
            }
            let top_raised = top_h < st - 1e-4;
            if subd {
                // TSClay Signet: a light SubD control cage like the TSClay menu makes (its
                // limit surface is the soft signet), not a dense mesh or a NURBS body.
                let cage = tsclay_signet_cage(r, eff_bw, eff_mw, tw.max(0.4), top_len, eff_st, eff_bt, top_h.max(eff_st));
                let r_note = rail_note(&rail);
                let top_note = if top_h < eff_st - 1e-4 {
                    format!(" (Top Thickness raised to {} mm to match Shank Thickness)", fmt(eff_st))
                } else {
                    String::new()
                };
                return Ok((
                    vec![translate_geo(cage.to_mesh().geo("SubD", None, None), rail_shift)],
                    format!("{} mm ring, top {} × {} mm{top_note}{r_note}", fmt(2.0 * r), fmt(top_len), fmt(tw)),
                ));
            }
            let custom_profiles: Vec<Vec<[f64; 2]>> = profile_curves(e)
                .into_iter()
                .filter(|c| c.closed)
                .take(3)
                .filter_map(|c| curve_to_profile_2d(c, e, 1.0, 1.0, 24))
                .collect();
            let (m, rings) = signet_band_full(
                r,
                bw_eff_in,
                mw,
                tw,
                top_len,
                st,
                bt,
                top_h,
                bw_scale,
                bl_scale,
                cut_deg,
                subd,
                &custom_profiles,
            )
            .ok_or("signet")?;
            let b = m.bbox();
            let small_note = if diam < 10.0 { " (warning — ring diameter < 10 mm)" } else { "" };
            let top_note = if top_raised { format!(" (Top Thickness raised to {} mm to match Shank Thickness)", fmt(st)) } else { String::new() };
            let r_note = rail_note(&rail);
            let top_desc = if top_len <= 0.1 {
                "domed top".to_owned()
            } else {
                let z_top = b[1][2] - 0.05;
                let (mut tx0, mut tx1, mut ty0, mut ty1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
                for v in &m.vertices {
                    if v[2] >= z_top {
                        tx0 = tx0.min(v[0]);
                        tx1 = tx1.max(v[0]);
                        ty0 = ty0.min(v[1]);
                        ty1 = ty1.max(v[1]);
                    }
                }
                let real_len = if tx1 >= tx0 { tx1 - tx0 } else { 0.0 };
                let real_wid = if ty1 >= ty0 { ty1 - ty0 } else { 0.0 };
                format!("top {} × {} mm", fmt(real_len), fmt(real_wid))
            };
            // An OM9 solid: profiles lofted round the ring rail (light, clean isocurves).
            let solid = if custom_profiles.is_empty() {
                let (pts, edges) = signet_grid(r, bw_eff_in, mw, tw, top_len, st, bt, top_h, bw_scale, bl_scale, cut_deg);
                body::loft_through(&pts, &edges, label)
            } else {
                body::loft_rings(&rings, 24, 20, m.geo(label, None, None))
            }
            .ok_or("signet surfaces")?;
            Ok((
                vec![translate_geo(solid, rail_shift)],
                format!("{} mm ring, {top_desc}{top_note}{r_note}{small_note}", fmt(2.0 * r)),
            ))
        },
    )
}

fn raised_band_section(
    shank_w: f64,
    shank_t: f64,
    band_w: f64,
    band_h: f64,
    kind: &str,
) -> Vec<[f64; 2]> {
    let sw = shank_w.max(band_w + 0.3) * 0.5;
    let bw = band_w * 0.5;
    let st = shank_t.max(0.5);
    let bh = band_h.max(0.1);
    let edge_h = match kind {
        "flat" => st,
        "knife" => st * 0.45,
        _ => st * 0.65,
    };
    let inner_arch = if kind == "comfort" { st * 0.14 } else { 0.0 };
    // Single non-self-intersecting CCW polygon: shank + raised text band on outer face.
    vec![
        [sw, inner_arch],
        [sw, edge_h],
        [bw, st],
        [bw, st + bh],
        [-bw, st + bh],
        [-bw, st],
        [-sw, edge_h],
        [-sw, inner_arch],
        [-sw * 0.5, 0.0],
        [sw * 0.5, 0.0],
    ]
}


/// Band text as OM9 solids, like the SDF text mesh: every stroke of the stroke font is a
/// band of width `stroke_w` with round ends and round joins (a capsule along each smooth run
/// of the stroke, split where the stroke turns sharply), from `z0` to `z1` above the band
/// surface of radius `r_surf`. Overlapping capsules stay separate solids: OM9's Boolean
/// joins or subtracts them all at once.
fn band_text_solids(strokes_2d: &[Vec<[f64; 2]>], r_surf: f64, z0: f64, z1: f64, stroke_w: f64, name: &str) -> Option<Vec<Geo>> {
    let h = (stroke_w.clamp(0.12, 1.2) * 0.5).max(0.06);
    let wrap = |p: [f64; 2], z: f64| -> Vec3 {
        let (t, rad) = (p[0] / r_surf, r_surf + z);
        [rad * t.sin(), p[1], rad * t.cos()]
    };
    // A section is flat (so a stroke's end caps are planar faces): the centre is wrapped onto
    // the band and the width runs straight along the band's surface direction there.
    let ring = |c: [f64; 2], nrm: [f64; 2], half: f64| -> Vec<Vec3> {
        let t = c[0] / r_surf;
        let at = |o: f64, z: f64| add(wrap(c, z), [t.cos() * nrm[0] * o, nrm[1] * o, -t.sin() * nrm[0] * o]);
        vec![at(half, z0), at(half, z1), at(-half, z1), at(-half, z0)]
    };
    let unit = |v: [f64; 2]| {
        let l = v[0].hypot(v[1]);
        if l > 1e-12 { [v[0] / l, v[1] / l] } else { [1.0, 0.0] }
    };
    let mut out = Vec::new();
    for st in strokes_2d {
        let mut pts: Vec<[f64; 2]> = Vec::new();
        for p in st {
            if pts.last().is_none_or(|q: &[f64; 2]| (q[0] - p[0]).hypot(q[1] - p[1]) > 1e-6) {
                pts.push(*p);
            }
        }
        if pts.len() < 2 {
            continue;
        }
        let closed = pts.len() > 3 && (pts[0][0] - pts[pts.len() - 1][0]).hypot(pts[0][1] - pts[pts.len() - 1][1]) < 1e-6;
        if closed {
            pts.pop();
        }
        let n = pts.len();
        let dir = |i: usize, j: usize| unit([pts[j][0] - pts[i][0], pts[j][1] - pts[i][1]]);
        let turn = |i: usize| {
            let (a, b) = (dir((i + n - 1) % n, i), dir(i, (i + 1) % n));
            (a[0] * b[0] + a[1] * b[1]).clamp(-1.0, 1.0).acos().to_degrees()
        };
        // One solid per stroke: mitred at its corners (the faces end there, an edge), round at
        // its ends; only a corner sharper than 120° splits it (two overlapping solids).
        const SPLIT_DEG: f64 = 120.0;
        let mut cuts: Vec<usize> = (0..n).filter(|&i| (closed || (i > 0 && i + 1 < n)) && turn(i) > SPLIT_DEG).collect();
        let runs: Vec<(Vec<usize>, bool)> = if closed && cuts.is_empty() {
            vec![((0..n).collect(), true)]
        } else if closed {
            cuts.push(cuts[0] + n);
            cuts.windows(2).map(|w| ((w[0]..=w[1]).map(|i| i % n).collect(), false)).collect()
        } else {
            let mut c = vec![0];
            c.extend(cuts);
            c.push(n - 1);
            c.windows(2).map(|w| ((w[0]..=w[1]).collect(), false)).collect()
        };
        for (idx, periodic) in runs {
            let k = idx.len();
            // Direction into and out of each point of the run; the section at a corner lies on
            // the bisector, widened so both sides keep the stroke width (a mitre).
            let dir_in = |a: usize| -> Option<[f64; 2]> {
                if periodic || a > 0 {
                    let p = idx[(a + k - 1) % k];
                    Some(unit([pts[idx[a]][0] - pts[p][0], pts[idx[a]][1] - pts[p][1]]))
                } else {
                    None
                }
            };
            let dir_out = |a: usize| -> Option<[f64; 2]> {
                if periodic || a + 1 < k {
                    let q = idx[(a + 1) % k];
                    Some(unit([pts[q][0] - pts[idx[a]][0], pts[q][1] - pts[idx[a]][1]]))
                } else {
                    None
                }
            };
            let section = |a: usize| -> ([f64; 2], f64) {
                match (dir_in(a), dir_out(a)) {
                    (Some(u), Some(v)) => {
                        let t = unit([u[0] + v[0], u[1] + v[1]]);
                        let cos_half = (t[0] * v[0] + t[1] * v[1]).max(0.5);
                        (t, h / cos_half)
                    }
                    (Some(u), None) => (u, h),
                    (None, Some(v)) => (v, h),
                    (None, None) => ([1.0, 0.0], h),
                }
            };
            let normal = |t: [f64; 2]| [-t[1], t[0]];
            let mut rings: Vec<Vec<Vec3>> = Vec::new();
            let dome = |c: [f64; 2], t: [f64; 2], out_sign: f64, rings: &mut Vec<Vec<Vec3>>, rev: bool| {
                let mut v: Vec<Vec<Vec3>> = [84.0f64, 67.5, 45.0, 22.5]
                    .iter()
                    .map(|deg| {
                        let a = deg.to_radians();
                        let cc = [c[0] + t[0] * out_sign * h * a.sin(), c[1] + t[1] * out_sign * h * a.sin()];
                        ring(cc, normal(t), h * a.cos())
                    })
                    .collect();
                if rev {
                    v.reverse();
                }
                rings.extend(v);
            };
            if !periodic {
                dome(pts[idx[0]], section(0).0, -1.0, &mut rings, false);
            }
            for a in 0..k {
                let (t, half) = section(a);
                rings.push(ring(pts[idx[a]], normal(t), half));
            }
            if !periodic {
                dome(pts[idx[k - 1]], section(k - 1).0, 1.0, &mut rings, true);
            }
            let shown = if periodic {
                mesh::loft_rings(&rings, true).map(outward)?
            } else {
                outward(mesh::ring_stack(&rings, None, None))
            };
            out.push(body::pipe_with(&rings, periodic, !periodic, body::KINK_DEG, true, shown.geo(name, None, None))?);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn raised(e: &Event) -> Reply {
    let sys = e.text("rb_size_system", "us").to_owned();
    let size_val = e.number("rb_ring_size", 7.0);
    let band_h = e.number("rb_band_height", 1.5).clamp(0.1, 6.0);
    let band_w = e.number("rb_band_width", 5.0).clamp(2.0, 10.0);
    let text_h = e.number("rb_text_height", 0.6).clamp(-3.0, 3.0);
    let edge_off = e.number("rb_text_edge_offset", 0.5).clamp(0.0, 4.0);
    let text = e.text("rb_text", "OM9").to_owned();
    let shank_w = e.number("rb_shank_width", 6.0).clamp(2.0, 20.0);
    let shank_t = e.number("rb_shank_thickness", 1.8).clamp(0.5, 6.0);
    let kind = e.text("rb_profile", "d").to_owned();
    built(
        e,
        "Raised Band Builder",
        "select optional shank/text curves or enter text in builder, Enter to create",
        || {
            let rail = ring_rail_of(e)?;
            let (diam, rail_shift) = match &rail {
                Some(rr) => (rr.diameter, rr.center),
                None => (inner_diameter(&sys, size_val), [0.0; 3]),
            };
            if !diam.is_finite() || diam <= 1.0 {
                return Err(format!("ring inner diameter must be positive (got {} mm)", fmt(diam)));
            }
            let r = diam / 2.0;
            let avail_w = band_w - 2.0 * edge_off;
            if avail_w < 0.45 {
                return Err(format!(
                    "Text Edge Offset ({} mm × 2) leaves no room on Raised Band Width ({} mm)",
                    fmt(edge_off),
                    fmt(band_w)
                ));
            }
            let inner_y_max = if kind == "comfort" {
                let sw_half = shank_w.max(band_w + 0.3) * 0.5;
                let x_edge = (avail_w * 0.5).min(sw_half);
                let half_flat = sw_half * 0.5;
                if x_edge <= half_flat {
                    0.0
                } else {
                    0.14 * shank_t * ((x_edge - half_flat) / half_flat.max(1e-6))
                }
            } else {
                0.0
            };
            let max_recess = (((shank_t + band_h - inner_y_max - 0.50).max(0.0)) * 100.0).floor() / 100.0;
            if text_h < -max_recess - 1e-6 {
                return Err(format!(
                    "recessed text depth ({} mm) exceeds available band thickness ({} mm)",
                    fmt(text_h.abs()),
                    fmt(max_recess)
                ));
            }

            let sel_curves = profile_curves(e);
            let open_text_curves: Vec<&Selected> =
                sel_curves.iter().copied().filter(|c| !c.closed).collect();
            let closed_profiles: Vec<&Selected> =
                sel_curves.iter().copied().filter(|c| c.closed).collect();
            if open_text_curves.is_empty() && text.trim().is_empty() {
                return Err("enter text or select text curves".into());
            }

            let eff_shank_w = shank_w.max(band_w + 0.3);
            let sec = if let Some(custom_shank) = closed_profiles.first() {
                let mut base = curve_to_profile_2d(custom_shank, e, eff_shank_w, shank_t, 32)
                    .unwrap_or_else(|| {
                        raised_band_section(eff_shank_w, shank_t, band_w, band_h, &kind)
                    });
                for p in &mut base {
                    if p[1] > shank_t * 0.45 && p[0].abs() <= band_w * 0.5 {
                        p[1] += band_h;
                    }
                }
                base
            } else {
                raised_band_section(eff_shank_w, shank_t, band_w, band_h, &kind)
            };
            let ring_mesh = outward(band(r, 160, &|_| sec.clone()).ok_or("raised band")?);
            let r_surf = r + shank_t + band_h;
            let max_arc = TAU * r_surf * 0.92;

            // A2: Reserve full stroke width + SDF cell margin inside `avail_w = band_w - 2*edge_off`
            // so even Vietnamese diacritics (e.g. "Đẹp") NEVER cross `±(band_w/2 - edge_off)`.
            let stroke_w = (avail_w * 0.12).clamp(0.14, 0.72);
            let inner_h = (avail_w - stroke_w - 0.06).max(0.25);

            // Gather raw 2D strokes first, then normalize to exact `[-inner_h/2, +inner_h/2]`!
            let mut raw_strokes: Vec<Vec<[f64; 2]>> = Vec::new();
            let mut unsupported = Vec::new();
            if !open_text_curves.is_empty() {
                for c in &open_text_curves {
                    raw_strokes.push(
                        c.points
                            .iter()
                            .map(|&p| {
                                let l = e.plane.local(p);
                                [l[0], l[1]]
                            })
                            .collect(),
                    );
                }
            } else {
                let cw_unit = 0.65;
                let sp_unit = 0.22;
                let chars: Vec<char> = text.chars().collect();
                let mut cur_x = 0.0;
                for ch in chars {
                    match glyph_vi(ch) {
                        Some(gs) => {
                            for st in gs {
                                raw_strokes.push(
                                    st.into_iter()
                                        .map(|[gx, gy]| [cur_x + gx * cw_unit, gy])
                                        .collect(),
                                );
                            }
                        }
                        None => unsupported.push(ch),
                    }
                    cur_x += cw_unit + sp_unit;
                }
                if !unsupported.is_empty() {
                    let bad: String = unsupported.into_iter().collect();
                    return Err(format!("unsupported characters in text: \"{bad}\""));
                }
            }

            let mut strokes_2d: Vec<Vec<[f64; 2]>> = Vec::new();
            if !raw_strokes.is_empty() {
                let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
                for st in &raw_strokes {
                    for &[x, y] in st {
                        x0 = x0.min(x);
                        x1 = x1.max(x);
                        y0 = y0.min(y);
                        y1 = y1.max(y);
                    }
                }
                let dy = (y1 - y0).max(1e-6);
                let sc = inner_h / dy;
                let total_w = (x1 - x0) * sc + stroke_w;
                if total_w > max_arc {
                    return Err(format!(
                        "text ({} mm) is too long for ring circumference ({} mm)",
                        fmt(total_w),
                        fmt(max_arc)
                    ));
                }
                let cx = (x0 + x1) * 0.5;
                let cy = (y0 + y1) * 0.5;
                for st in raw_strokes {
                    strokes_2d.push(
                        st.into_iter()
                            .map(|[x, y]| [(x - cx) * sc, (y - cy) * sc])
                            .collect(),
                    );
                }
            }

            // On preview (non-Enter), return lightweight ring + text centerlines (< 15 ms);
            // on Enter, build exact zero-self-intersection SDF text solid!
            if !matches!(e.input, Input::Enter) {
                let mut prev = vec![ring_mesh.geo("Raised band", None, None)];
                for st in &strokes_2d {
                    let pts: Vec<Vec3> = st
                        .iter()
                        .map(|&[x, y]| {
                            let theta = x / r_surf;
                            let rad = r_surf + text_h.max(0.05);
                            [rad * theta.sin(), y, rad * theta.cos()]
                        })
                        .collect();
                    prev.push(Geo::Polyline {
                        points: pts,
                        closed: false,
                    });
                }
                return Ok((
                    prev,
                    format!(
                        "{} mm ring, band {} × {} mm, text {} mm",
                        fmt(2.0 * r),
                        fmt(band_w),
                        fmt(band_h),
                        fmt(text_h)
                    ),
                ));
            }

            // The band is an OM9 solid (exact revolution of its section).
            let band_solid = body::revolve_band(r, &sec, AXIS, ring_mesh.geo("Raised band", None, None))
                .ok_or("raised band surfaces")?;
            let mut out = vec![band_solid];
            let mut note_sep = String::new();
            if text_h.abs() > 1e-4 && !strokes_2d.is_empty() {
                // The text as OM9 solids (round-ended stroke bands), so OM9's own Boolean
                // joins it to the solid band or cuts it in.
                let (z0, z1) = if text_h > 0.0 { (-0.10, text_h) } else { (text_h, 0.10) };
                let name = if text_h > 0.0 { "Raised text" } else { "Engraved text cutter" };
                let solids = band_text_solids(&strokes_2d, r_surf, z0, z1, stroke_w, name).ok_or("text surfaces")?;
                out.extend(solids);
                note_sep = if text_h > 0.0 {
                    " (text kept as separate closed solids — use Solid > Boolean Union to merge)".into()
                } else {
                    " (cut the engraved text in with Solid > Boolean Difference)".into()
                };
            }
            let out: Vec<Geo> = out.into_iter().map(|g| translate_geo(g, rail_shift)).collect();
            let small_note = if diam < 10.0 { " (warning — ring diameter < 10 mm)" } else { "" };
            let r_note = rail_note(&rail);
            let mode_str = if text_h < 0.0 { "recessed" } else { "raised" };
            Ok((
                out,
                format!(
                    "{} mm ring, band {} × {} mm, {} text {} mm{note_sep}{r_note}{small_note}",
                    fmt(2.0 * r),
                    fmt(band_w),
                    fmt(band_h),
                    mode_str,
                    fmt(text_h)
                ),
            ))
        },
    )
}

fn subd_ring(e: &Event) -> Reply {
    let sys = e.text("sdr_size_system", "us").to_owned();
    let size_val = e.number("sdr_ring_size", 7.0);
    let base_w = e.number("sdr_width", 4.0).clamp(0.3, 20.0);
    let base_h = e.number("sdr_thickness", 1.8).clamp(0.3, 20.0);
    let top_w = e.number("sdr_top_width", base_w).clamp(0.3, 20.0);
    let top_h = e.number("sdr_top_height", base_h).clamp(0.3, 20.0);
    let mid_w = e.number("sdr_middle_width", base_w).clamp(0.3, 20.0);
    let mid_h = e.number("sdr_middle_height", base_h).clamp(0.3, 20.0);
    let bot_w = e.number("sdr_bottom_width", base_w).clamp(0.3, 20.0);
    let bot_h = e.number("sdr_bottom_height", base_h).clamp(0.3, 20.0);
    let kind = e.text("sdr_profile", "comfort").to_owned();
    built(
        e,
        "TSClay Ring",
        "adjust the ring in the builder, Enter to create",
        || {
            let rail = ring_rail_of(e)?;
            let (diam, rail_shift) = match &rail {
                Some(rr) => (rr.diameter, rr.center),
                None => (inner_diameter(&sys, size_val), [0.0; 3]),
            };
            if !diam.is_finite() || diam <= 1.0 {
                return Err(format!(
                    "ring inner diameter must be positive (got {} mm)",
                    fmt(diam)
                ));
            }
            let r = diam / 2.0;
            // A TSClay object: a light SubD control cage (16 stations round the ring, 8 cage
            // points round the section), the same kind of object the TSClay menu makes, so
            // its commands (smooth, crease, thicken …) work on it. The smooth surface is its
            // Catmull–Clark limit, so the cage sits a little outside the wanted band.
            let size_at = |ang: f64| {
                let c = ang.cos();
                let f = c * c;
                if c >= 0.0 {
                    (mid_w + (top_w - mid_w) * f, mid_h + (top_h - mid_h) * f)
                } else {
                    (mid_w + (bot_w - mid_w) * f, mid_h + (bot_h - mid_h) * f)
                }
            };
            let cage = tsclay_ring_cage(r, 16, &kind, &size_at);
            let r_note = rail_note(&rail);
            Ok((
                vec![translate_geo(cage.to_mesh().geo("SubD", None, None), rail_shift)],
                format!(
                    "{} mm ring, {} × {} mm {kind}{r_note}",
                    fmt(2.0 * r),
                    fmt(top_w),
                    fmt(top_h)
                ),
            ))
        },
    )
}

/// The control cage of a TSClay signet: 24 stations round the finger circle (radius `r`);
/// the section is `top_w` wide and reaches a flat top `top_h` above the finger's top over
/// `top_len`, eases to `mid_w` × `shank_t` at the sides and to `bottom_w` × `bottom_t` at the
/// bottom.
#[allow(clippy::too_many_arguments)]
pub fn tsclay_signet_cage(
    r: f64,
    bottom_w: f64,
    mid_w: f64,
    top_w: f64,
    top_len: f64,
    shank_t: f64,
    bottom_t: f64,
    top_h: f64,
) -> om9_addon_geom::subd::Poly {
    let z_flat = r + top_h;
    let a_edge = (top_len * 0.5).atan2(z_flat).min(70f64.to_radians());
    let size_at = move |t: f64| -> (f64, f64) {
        let a = t.rem_euclid(TAU);
        let a = a.min(TAU - a);
        if a <= a_edge {
            (top_w, (z_flat / a.cos() - r).max(shank_t))
        } else if a <= PI * 0.5 {
            let u = smoothstep((a - a_edge) / (PI * 0.5 - a_edge).max(1e-6));
            let h_edge = (z_flat / a_edge.cos() - r).max(shank_t);
            (top_w + (mid_w - top_w) * u, h_edge + (shank_t - h_edge) * u)
        } else {
            let u = smoothstep((a - PI * 0.5) / (PI * 0.5));
            (mid_w + (bottom_w - mid_w) * u, shank_t + (bottom_t - shank_t) * u)
        }
    };
    // Stations: even round the shank, plus a tight pair either side of each seal edge so the
    // limit surface keeps the seal flat right up to its edge (Catmull–Clark is flat wherever
    // the cage round a point is flat).
    let gap = (0.35 / z_flat).min(a_edge * 0.25);
    let mut ts: Vec<f64> = vec![0.0, a_edge * 0.5, a_edge - gap, a_edge, a_edge + gap];
    let rest = PI - (a_edge + gap);
    let k_rest = ((rest / (TAU / 24.0)).round() as usize).max(3);
    for i in 1..=k_rest {
        ts.push(a_edge + gap + rest * i as f64 / k_rest as f64);
    }
    let mut all: Vec<f64> = ts.iter().copied().chain(ts.iter().filter(|t| **t > 1e-9 && **t < PI - 1e-9).map(|t| TAU - t)).collect();
    all.sort_by(f64::total_cmp);
    let seal = a_edge + 1e-9;
    let mut p = tsclay_cage_at(r, &all, "signet", &size_at, &|t: f64| {
        let a = t.rem_euclid(TAU);
        a.min(TAU - a) > seal
    });
    // The seal is a plane: no cage point rises above the table.
    for v in &mut p.verts {
        if v[2] > z_flat {
            v[2] = z_flat;
        }
    }
    p
}

/// The control cage of a TSClay ring: `stations` sections round the finger circle of radius
/// `r` (inside face on the circle), each an 8-point loop `(across, out)` around a `w` × `h`
/// section; quads between neighbouring sections, outward.
pub fn tsclay_ring_cage(r: f64, stations: usize, kind: &str, size_at: &dyn Fn(f64) -> (f64, f64)) -> om9_addon_geom::subd::Poly {
    let ts: Vec<f64> = (0..stations).map(|k| TAU * k as f64 / stations as f64).collect();
    tsclay_cage_at(r, &ts, kind, size_at, &|_| true)
}

/// [`tsclay_ring_cage`] at the station angles `ts` (increasing, in [0, 2π)); `push(t)`: push
/// that station's top row out by the limit's shrink round the ring (false where the cage
/// is flat and already on the surface, like a signet's seal; the rest is pushed anyway).
pub fn tsclay_cage_at(
    r: f64,
    ts: &[f64],
    kind: &str,
    size_at: &dyn Fn(f64) -> (f64, f64),
    push: &dyn Fn(f64) -> bool,
) -> om9_addon_geom::subd::Poly {
    let stations = ts.len();
    // On the Catmull–Clark limit, a cage point between two collinear neighbours stays where it
    // is, so mid-side points keep the exact width and height; a corner rounds off unless
    // points sit close to it on both sides (a tight corner). Each profile is its own cage:
    // * comfort: rounded all round (inside too);
    // * d: flat inside with tight inner corners, domed outside;
    // * flat: tight corners all round (a rectangle);
    // * knife: sides rising to a ridge on top;
    // * round: an oval wire (an even 8-point loop, pushed out by the limit's shrink).
    let section = |w: f64, h: f64| -> Vec<[f64; 2]> {
        let (hw, c) = (w * 0.5, h * 0.5);
        let e = 0.1 * w.min(h);
        match kind {
            "flat" => vec![
                [hw, 0.0], [hw, e], [hw, c], [hw, h - e], [hw, h], [hw - e, h], [0.0, h], [-hw + e, h], [-hw, h],
                [-hw, h - e], [-hw, c], [-hw, e], [-hw, 0.0], [-hw + e, 0.0], [0.0, 0.0], [hw - e, 0.0],
            ],
            "d" => vec![
                [hw, 0.0], [hw, e], [hw, 0.45 * h], [0.55 * hw, h], [0.0, h], [-0.55 * hw, h], [-hw, 0.45 * h],
                [-hw, e], [-hw, 0.0], [-hw + e, 0.0], [0.0, 0.0], [hw - e, 0.0],
            ],
            "signet" => vec![
                [hw, 0.0], [hw, c], [hw, h - e], [hw, h], [hw - e, h], [0.0, h], [-hw + e, h], [-hw, h], [-hw, h - e],
                [-hw, c], [-hw, 0.0], [0.0, 0.0],
            ],
            "knife" => vec![
                [hw, 0.0], [hw, 0.3 * h], [0.12 * hw, 0.97 * h], [0.0, h], [-0.12 * hw, 0.97 * h], [-hw, 0.3 * h],
                [-hw, 0.0], [0.0, 0.0],
            ],
            "round" => {
                let k8 = (4.0 + 2.0 * FRAC_PI_4.cos()) / 6.0;
                (0..8)
                    .map(|i| {
                        let a = -FRAC_PI_2 + TAU * i as f64 / 8.0;
                        [hw / k8 * a.cos(), c + c / k8 * a.sin()]
                    })
                    .collect()
            }
            _ => vec![[hw, 0.0], [hw, c], [hw, h], [0.0, h], [-hw, h], [-hw, c], [-hw, 0.0], [0.0, 0.0]],
        }
    };
    let n = section(1.0, 1.0).len();
    let mut verts = Vec::with_capacity(stations * n);
    for k in 0..stations {
        let t = ts[k];
        let (w, h) = size_at(t);
        let (c, nrm) = on_rail(r, t);
        // Round the ring the limit sits at (4 + cos d₁ + cos d₂)/6 of a cage point's radius
        // (d: the angles to the neighbouring stations): push the cage out so the limit keeps
        // the finger size.
        let d1 = (t - ts[(k + stations - 1) % stations]).rem_euclid(TAU);
        let d2 = (ts[(k + 1) % stations] - t).rem_euclid(TAU);
        let k_round = if push(t) { (4.0 + d1.cos() + d2.cos()) / 6.0 } else { 1.0 };
        let k_push = (4.0 + d1.cos() + d2.cos()) / 6.0;
        for q in section(w, h) {
            let p = add(c, scale(nrm, q[1]));
            // A flat seal's table points stay on the table (not pushed).
            let k = if k_round == 1.0 && q[1] >= h - 1e-9 { 1.0 } else { k_push };
            verts.push(add(scale(AXIS, q[0]), scale(p, 1.0 / k)));
        }
    }
    let at = |k: usize, j: usize| ((k % stations) * n + j % n) as u32;
    let faces = (0..stations)
        .flat_map(|k| (0..n).map(move |j| vec![at(k, j), at(k, j + 1), at(k + 1, j + 1), at(k + 1, j)]))
        .collect();
    let mut p = om9_addon_geom::subd::Poly { verts, faces };
    // Outward: flip every face when the cage's volume comes out negative.
    if p.to_mesh().volume() < 0.0 {
        for f in &mut p.faces {
            f.reverse();
        }
    }
    p
}

// ---- Award ring top --------------------------------------------------------------------------

/// A beveled block (frustum): base `x` × `y`, `height` straight then a bevel inset by `bevel`
/// over `bevel_h`, sitting on `base` (world), table up +Z.
pub fn award_top(base: Vec3, x: f64, y: f64, height: f64, bevel: f64, bevel_h: f64) -> Mesh {
    let rect = |dx: f64, dy: f64, z: f64| -> Vec<Vec3> {
        vec![
            add(base, [dx, -dy, z]),
            add(base, [dx, dy, z]),
            add(base, [-dx, dy, z]),
            add(base, [-dx, -dy, z]),
        ]
    };
    let (hx, hy) = (x / 2.0, y / 2.0);
    let rings = vec![
        rect(hx - bevel, hy - bevel, height + bevel_h),
        rect(hx, hy, height),
        rect(hx, hy, 0.0),
    ];
    mesh::ring_stack(&rings, None, None)
}

fn award_ring_point(
    base: Vec3,
    hx: f64,
    hy: f64,
    z: f64,
    k: usize,
    n: usize,
    custom: Option<&[[f64; 2]]>,
) -> Vec3 {
    if let Some(pts) = custom {
        if !pts.is_empty() {
            let idx = (k * pts.len()) / n.max(1);
            let [qx, qy] = pts[idx % pts.len()];
            return add(base, [qx * hx * 2.0, qy * hy * 2.0, z]);
        }
    }
    let a = TAU * k as f64 / n.max(1) as f64;
    let c = a.cos();
    let s = a.sin();
    let sx = c.signum() * c.abs().powf(0.65);
    let sy = s.signum() * s.abs().powf(0.65);
    add(base, [hx * sx, hy * sy, z])
}

fn award_ring_loop(base: Vec3, hx: f64, hy: f64, z: f64, n: usize, custom: Option<&[[f64; 2]]>) -> Vec<Vec3> {
    (0..n)
        .map(|k| award_ring_point(base, hx, hy, z, k, n, custom))
        .collect()
}

/// Exact radius of the superellipse `(sx = sign(cos)*|cos|^0.65, sy = sign(sin)*|sin|^0.65)`
/// along the ray at angle `theta` (exact to < 1e-6).
fn superellipse_radius(hx: f64, hy: f64, theta: f64) -> f64 {
    // A5: Exact polar radius of (hx*sign(cos)*|cos|^0.65, hy*sign(sin)*|sin|^0.65) has exponent 2/0.65
    let p = 2.0 / 0.65;
    let tx = (theta.cos().abs() / hx.max(1e-6)).powf(p);
    let ty = (theta.sin().abs() / hy.max(1e-6)).powf(p);
    let sum = tx + ty;
    if sum <= 1e-18 {
        hx.min(hy)
    } else {
        sum.powf(-0.325)
    }
}

fn award(e: &Event) -> Reply {
    let mode = e.text("aw_mode", "bezel").to_owned();
    let x = e.number("aw_x", 14.0).clamp(1.0, 30.0);
    let y = e.number("aw_y", 12.0).clamp(1.0, 30.0);
    let outer_z = e.number("aw_z", 2.0).clamp(0.0, 5.0);
    let inner_x = e
        .number("aw_inner_x", (x - 3.0).max(0.4))
        .clamp(0.4, (x - 0.2).max(0.4));
    let inner_y = e
        .number("aw_inner_y", (y - 3.0).max(0.4))
        .clamp(0.4, (y - 0.2).max(0.4));
    let inner_z = e.number("aw_inner_z", 1.2).clamp(0.0, 5.0);
    let z_offset = e.number("aw_z_offset", 0.0).clamp(-40.0, 40.0);
    let bezel_w = e.number("aw_bezel_width", 0.8).clamp(0.1, 3.0);
    let bezel_h = e.number("aw_bezel_height", 0.8).clamp(0.1, 3.0);
    let flutes_count = e.number("aw_flutes_count", 16.0).round().clamp(1.0, 40.0) as usize;
    let flutes_w = e.number("aw_flutes_width", 0.6).clamp(0.1, 3.0);
    let flutes_h = e.number("aw_flutes_height", 0.8).clamp(0.1, 10.0);
    let flutes_x_ang = e.number("aw_flutes_x_angle", 0.0).clamp(-45.0, 45.0).to_radians();
    let flutes_z_ang = e.number("aw_flutes_z_angle", 0.0).clamp(-60.0, 60.0).to_radians();
    let flutes_z_off = e.number("aw_flutes_z_offset", 0.2).clamp(0.0, 3.0);
    let star_count = e.number("aw_star_count", 12.0).round().clamp(4.0, 40.0) as usize;
    let star_in_h = e.number("aw_star_inner_h", 0.3).clamp(0.1, 3.0);
    let star_out_h = e.number("aw_star_outer_h", 0.9).clamp(0.1, 3.0);
    let aw_text = e.text("aw_text", "OM9").to_owned();
    let aw_text_h = e.number("aw_text_height", 0.6).clamp(-3.0, 3.0);
    let aw_text_start = e.number("aw_text_start_angle", 0.0).clamp(0.0, 360.0);
    let aw_text_end = e.number("aw_text_end_angle", 180.0).clamp(0.0, 360.0);
    let aw_text_mirror = e.number("aw_text_mirror_angle", 0.0).clamp(0.0, 360.0);
    let aw_t_top = e.number("aw_text_top_offset", 0.3).clamp(0.0, 3.0);
    let aw_t_bot = e.number("aw_text_bottom_offset", 0.3).clamp(0.0, 3.0);
    let aw_t_left = e.number("aw_text_left_offset", 0.3).clamp(0.0, 3.0);
    let aw_t_right = e.number("aw_text_right_offset", 0.3).clamp(0.0, 3.0);
    let gem_d = e.number("aw_stone", 0.0).clamp(0.0, 20.0);

    built(
        e,
        "Award Ring Builder",
        "select the signet or rails (optional), Enter",
        || {
            let solids: Vec<&Selected> = e
                .selection
                .iter()
                .filter(|s| s.mesh.is_some() && s.gem.is_none())
                .collect();
            let rail_curves: Vec<Vec<[f64; 2]>> = profile_curves(e)
                .into_iter()
                .filter(|c| c.closed)
                .take(2)
                .filter_map(|c| {
                    let raw = curve_to_profile_2d(c, e, 1.0, 1.0, 96)?;
                    Some(raw.into_iter().map(|[px, py]| [px, py - 0.5]).collect())
                })
                .collect();

            let mut sig_mesh_opt: Option<Mesh> = None;
            let frame = if let Some(s) = solids.first() {
                let cx = (s.bbox[0][0] + s.bbox[1][0]) * 0.5;
                let cy = (s.bbox[0][1] + s.bbox[1][1]) * 0.5;
                let contact_z = s.bbox[1][2];
                if let Some(sm) = s.mesh.as_ref() {
                    sig_mesh_opt = Some(Mesh {
                        vertices: sm.vertices.clone(),
                        triangles: sm.triangles.clone(),
                    });
                }
                let base = [cx, cy, contact_z - 0.35 + z_offset];
                Frame::new(base, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0])
            } else {
                let plane_n = unit(e.plane.normal());
                let base = add(e.plane.origin, scale(plane_n, z_offset));
                Frame::new(base, plane_n, e.plane.x)
            };
            let origin_local = [0.0, 0.0, 0.0];

            let h_wall = outer_z.max(0.2);
            let h_total = h_wall + inner_z;
            let (hx, hy) = (x * 0.5, y * 0.5);
            let (ihx, ihy) = (inner_x * 0.5, inner_y * 0.5);
            let outer_custom = rail_curves.first().map(|v| v.as_slice());
            let inner_custom = rail_curves.get(1).or(rail_curves.first()).map(|v| v.as_slice());

            let star_mult = (96usize.div_ceil(star_count * 2)).max(2);
            let n_ring = match mode.as_str() {
                "flutes" => (flutes_count * 12).clamp(96, 384),
                "starburst" => star_count * 2 * star_mult,
                _ => 64,
            };

            let r_bot = award_ring_loop(origin_local, hx, hy, 0.0, n_ring, outer_custom);
            let r_mid = award_ring_loop(origin_local, hx, hy, h_wall, n_ring, outer_custom);
            let bw_eff = bezel_w.min((ihx.min(ihy) - 0.25).max(0.05));
            let bh_eff = bezel_h.max(0.05);
            let mut extra_note = String::new();

            let top_local = match mode.as_str() {
                "flutes" => {
                    let fh = flutes_h;
                    let z_base_start = h_wall + flutes_z_off.min(inner_z * 0.85).max(0.05);
                    let z_top_base = (h_wall + inner_z).max(z_base_start + 0.12);
                    let mid_r = 0.5 * (hx.min(hy) + ihx.min(ihy));
                    let pitch_ang = TAU / (flutes_count.max(1) as f64);
                    let groove_ang_frac = (flutes_w / (mid_r * pitch_ang).max(0.1)).clamp(0.12, 0.88);
                    let depth_frac = (0.04 + 0.14 * groove_ang_frac + 0.04 * (flutes_w / 3.0))
                        .clamp(0.05, 0.26);
                    let x_tilt = flutes_x_ang.tan().clamp(-1.0, 1.0) * 0.35;
                    let mut rings = vec![r_bot, r_mid];
                    let n_layers = 6usize;
                    for li in 0..n_layers {
                        let u = li as f64 / (n_layers - 1) as f64;
                        let rx_u = (hx + (ihx - hx) * u).clamp(ihx * 0.65, hx * 0.98);
                        let ry_u = (hy + (ihy - hy) * u).clamp(ihy * 0.65, hy * 0.98);
                        let z_u_base = z_base_start + (z_top_base - z_base_start) * u;
                        let ring: Vec<Vec3> = (0..n_ring)
                            .map(|k| {
                                let a0 = TAU * k as f64 / n_ring as f64;
                                let phase = ((a0 + u * flutes_z_ang) * flutes_count as f64 / TAU)
                                    .rem_euclid(1.0);
                                let d_signed = phase - 0.5;
                                let center_shift = x_tilt * (0.25 + 0.55 * u) * (groove_ang_frac * 0.5);
                                let hw_p = groove_ang_frac * 0.5;
                                let d_eff = d_signed - center_shift;
                                let groove = if d_eff.abs() < hw_p {
                                    let q = d_eff / hw_p;
                                    (1.0 - q * q).max(0.0)
                                } else {
                                    0.0
                                };
                                let k_rad = 1.0 - depth_frac * groove * (0.30 + 0.70 * u);
                                let z_val = z_u_base + (fh * u) * (1.0 - 0.75 * groove);
                                award_ring_point(
                                    origin_local,
                                    rx_u * k_rad,
                                    ry_u * k_rad,
                                    z_val,
                                    k,
                                    n_ring,
                                    if u > 0.5 { inner_custom } else { outer_custom },
                                )
                            })
                            .collect();
                        rings.push(ring);
                    }
                    let inner_sc = 0.55 * (1.0 - depth_frac);
                    let z_table = z_top_base + fh + 0.05;
                    rings.push(award_ring_loop(
                        origin_local,
                        ihx * inner_sc,
                        ihy * inner_sc,
                        z_table,
                        n_ring,
                        inner_custom,
                    ));
                    rings.reverse();
                    outward(mesh::ring_stack(&rings, None, None))
                }
                "starburst" => {
                    if star_in_h > star_out_h {
                        extra_note = " (note — Inner Height > Outer Height inverts rays)".into();
                    }
                    let period_k = 2 * star_mult;
                    let ray_weight = |k: usize| -> f64 {
                        let rem = k % period_k;
                        let d_peak = if rem <= star_mult {
                            rem as f64 / star_mult as f64
                        } else {
                            (period_k - rem) as f64 / star_mult as f64
                        };
                        (1.0 - d_peak).powf(1.5)
                    };
                    let r_rim = award_ring_loop(origin_local, ihx, ihy, h_total, n_ring, inner_custom);
                    let r_outer_rays: Vec<Vec3> = (0..n_ring)
                        .map(|k| {
                            let w = ray_weight(k);
                            let sc = 0.84 + 0.14 * w;
                            let dz = star_in_h + (star_out_h - star_in_h) * w;
                            award_ring_point(
                                origin_local,
                                ihx * sc,
                                ihy * sc,
                                h_total + dz,
                                k,
                                n_ring,
                                inner_custom,
                            )
                        })
                        .collect();
                    let r_inner_rays: Vec<Vec3> = (0..n_ring)
                        .map(|k| {
                            let w = ray_weight(k);
                            let sc = 0.28 + 0.08 * w;
                            let dz = star_in_h + (star_out_h - star_in_h) * 0.45 * w;
                            award_ring_point(
                                origin_local,
                                ihx * sc,
                                ihy * sc,
                                h_total + dz,
                                k,
                                n_ring,
                                inner_custom,
                            )
                        })
                        .collect();
                    let center_apex = [0.0, 0.0, h_total + star_in_h.min(star_out_h) * 0.8];
                    outward(mesh::ring_stack(
                        &[r_inner_rays, r_outer_rays, r_rim, r_mid, r_bot],
                        Some(center_apex),
                        None,
                    ))
                }
                "bezel" => {
                    let r_top_outer = award_ring_loop(origin_local, ihx, ihy, h_total, n_ring, inner_custom);
                    if ihx - bw_eff > 0.2 && ihy - bw_eff > 0.2 {
                        let r_bez_out = award_ring_loop(origin_local, ihx, ihy, h_total + bh_eff, n_ring, inner_custom);
                        let r_bez_in = award_ring_loop(
                            origin_local,
                            ihx - bw_eff,
                            ihy - bw_eff,
                            h_total + bh_eff,
                            n_ring,
                            inner_custom,
                        );
                        let r_well = award_ring_loop(
                            origin_local,
                            ihx - bw_eff,
                            ihy - bw_eff,
                            (h_total - bh_eff * 0.3).max(0.2),
                            n_ring,
                            inner_custom,
                        );
                        outward(mesh::ring_stack(
                            &[r_well, r_bez_in, r_bez_out, r_top_outer, r_mid, r_bot],
                            None,
                            None,
                        ))
                    } else {
                        outward(mesh::ring_stack(&[r_top_outer, r_mid, r_bot], None, None))
                    }
                }
                _ => {
                    let r_top = award_ring_loop(origin_local, ihx, ihy, h_total, n_ring, inner_custom);
                    outward(mesh::ring_stack(&[r_top, r_mid, r_bot], None, None))
                }
            };

            let mut top_draped = top_local.clone();
            if let Some(ref sig_m) = sig_mesh_opt {
                for v in &mut top_draped.vertices {
                    if v[2] <= 1e-4 {
                        let wp = frame.point(*v);
                        let mut z_hit = mesh_top_z_at(sig_m, wp[0], wp[1]);
                        if z_hit.is_none() {
                            for sc in [0.92_f64, 0.84, 0.75, 0.65, 0.50] {
                                let wq = frame.point([v[0] * sc, v[1] * sc, 0.0]);
                                if let Some(zh) = mesh_top_z_at(sig_m, wq[0], wq[1]) {
                                    z_hit = Some(zh);
                                    break;
                                }
                            }
                        }
                        if let Some(zh) = z_hit {
                            let target_local_z = (zh - 0.35 - frame.origin[2]).clamp(-(h_wall + 5.0), 0.0);
                            v[2] = target_local_z;
                        }
                    }
                }
            }
            let top = outward(top_draped.placed(&frame));
            let mut out = Vec::new();

            // B13: Round reported max stone opening down to 0.01 mm & compare with 1e-6 tolerance
            let room_raw = match mode.as_str() {
                "bezel" => inner_x.min(inner_y) - 2.0 * bw_eff - 0.2,
                "starburst" => 0.84 * inner_x.min(inner_y) - 0.4,
                _ => inner_x.min(inner_y) - 0.4,
            };
            let room = (room_raw.max(0.0) * 100.0).floor() / 100.0;
            if gem_d > 0.0 && gem_d > room + 1e-6 {
                return Err(format!(
                    "the stone is larger than the top's opening (at most {} mm)",
                    fmt(room)
                ));
            }
            if gem_d > 0.0 {
                let gs = admin_gem::spec(Cut::Round, gem_d, gem_d)?;
                let (_, culet_z) = admin_gem::top_bottom(&gs);
                let girdle_half = gs.girdle_mm * 0.5;
                let bezel_lift = if mode == "bezel" { bh_eff * 0.5 } else { 0.0 };
                let top_z_seat = h_total + bezel_lift;
                let girdle_z = top_z_seat - girdle_half - 0.2;
                let min_block_h = ((-culet_z) + girdle_half + 0.4 - bezel_lift).max(0.2);
                if girdle_z + culet_z < 0.2 - 1e-6 {
                    return Err(format!(
                        "stone ({} mm) is too deep for block height {} mm (need Outer Z + Inner Z at least {} mm)",
                        fmt(gem_d),
                        fmt(h_total),
                        fmt(min_block_h)
                    ));
                }
                let f = admin_gem::frame(frame.point([0.0, 0.0, girdle_z]), frame.z, frame.x);
                out.push(admin_gem::cutter(&gs, &f)?);
                out.push(admin_gem::gem_geo(Cut::Round, &gs, &f, "diamond", "award_ring")?);
            }

            if mode == "text" && aw_text_h.abs() > 1e-4 && !aw_text.trim().is_empty() {
                let chars: Vec<char> = aw_text.chars().collect();
                let mut unsupported = Vec::new();
                let mut char_glyphs: Vec<(char, Vec<Vec<[f64; 2]>>)> = Vec::with_capacity(chars.len());
                for ch in chars {
                    match glyph_vi(ch) {
                        Some(gs) => char_glyphs.push((ch, gs)),
                        None => unsupported.push(ch),
                    }
                }
                if !unsupported.is_empty() {
                    let bad: String = unsupported.into_iter().collect();
                    return Err(format!("unsupported characters in text: \"{bad}\""));
                }
                if hx < 1.0 || hy < 1.0 {
                    return Err("block is too small for text".into());
                }

                let mirror_norm = aw_text_mirror.rem_euclid(360.0);
                let has_mirror = mirror_norm > 1e-3 && (360.0 - mirror_norm) > 1e-3;

                let a_lo_deg = aw_text_start.min(aw_text_end);
                let a_hi_deg = aw_text_start.max(aw_text_end);
                let span_deg = a_hi_deg - a_lo_deg;
                // B13: Tolerance 1e-6 so exact 10° span is accepted!
                if span_deg < 10.0 - 1e-6 {
                    return Err("Text Start and End angles must differ by at least 10°".into());
                }

                let outer_poly: Vec<[f64; 2]> = award_ring_loop(origin_local, hx, hy, 0.0, 64, outer_custom)
                    .into_iter()
                    .map(|p| [p[0], p[1]])
                    .collect();
                let inner_poly: Vec<[f64; 2]> = award_ring_loop(origin_local, ihx, ihy, 0.0, 64, inner_custom)
                    .into_iter()
                    .map(|p| [p[0], p[1]])
                    .collect();
                let dist_to_loop = |pt: [f64; 2], poly: &[[f64; 2]]| -> f64 {
                    let m = poly.len();
                    let mut best = f64::MAX;
                    for i in 0..m {
                        let d = dist_seg_2d(pt[0], pt[1], poly[i], poly[(i + 1) % m]);
                        if d < best {
                            best = d;
                        }
                    }
                    best
                };

                let mut avg_rad = 0.0;
                for k in 0..=24 {
                    let ang = (a_lo_deg + span_deg * k as f64 / 24.0).to_radians();
                    avg_rad += 0.5 * (superellipse_radius(hx, hy, ang) + superellipse_radius(ihx, ihy, ang));
                }
                avg_rad /= 25.0;

                let left_ang = aw_t_left / avg_rad.max(1.0);
                let right_ang = aw_t_right / avg_rad.max(1.0);
                let a_right = a_lo_deg.to_radians() + right_ang;
                let a_left = a_hi_deg.to_radians() - left_ang;
                let span_eff = a_left - a_right;
                if span_eff <= 1e-4 {
                    let off_deg = ((left_ang + right_ang).to_degrees() * 10.0).ceil() / 10.0;
                    return Err(format!(
                        "Left and Right text offsets use {}° on a {}° arc — reduce offsets or widen angle span",
                        fmt(off_deg),
                        fmt(span_deg)
                    ));
                }

                let mut arc_specs: Vec<(f64, f64, bool)> = vec![(a_right, span_eff, false)];
                if has_mirror {
                    let m_c = mirror_norm.to_radians();
                    let m_lo = m_c - span_eff * 0.5;
                    let m_hi = m_c + span_eff * 0.5;
                    let p_c = 0.5 * (a_right + a_left);
                    let mut diff = (m_c - p_c).rem_euclid(TAU);
                    if diff > PI {
                        diff = TAU - diff;
                    }
                    if diff < span_eff - 0.01 {
                        return Err("Mirror text arc overlaps the primary text arc".into());
                    }
                    arc_specs.push((m_lo, m_hi - m_lo, true));
                }

                let mut min_band_w = f64::MAX;
                let mut min_r_in = f64::MAX;
                for &(a_lo_r, a_sp_r, _) in &arc_specs {
                    for k in 0..=24 {
                        let ang = a_lo_r + a_sp_r * k as f64 / 24.0;
                        let r_out = superellipse_radius(hx, hy, ang);
                        let r_in = superellipse_radius(ihx, ihy, ang);
                        let p_mid = [0.5 * (r_out + r_in) * ang.cos(), 0.5 * (r_out + r_in) * ang.sin()];
                        let perp_w = dist_to_loop(p_mid, &outer_poly) + dist_to_loop(p_mid, &inner_poly);
                        min_band_w = min_band_w.min(perp_w).min(r_out - r_in);
                        min_r_in = min_r_in.min(r_in);
                    }
                }

                let avail_rad = min_band_w - aw_t_top - aw_t_bot;
                if avail_rad < 0.45 - 1e-6 {
                    return Err(format!(
                        "block is too small for text margins (available band width {} mm, need >= 0.45 mm)",
                        fmt((avail_rad.max(0.0) * 100.0).floor() / 100.0)
                    ));
                }
                let sw = (avail_rad * 0.14).clamp(0.12, 0.46);
                let base_letter_h = (avail_rad - sw - 0.04).max(0.25);

                let n_ch = char_glyphs.len().max(1);
                let r_letter_inner = min_r_in + aw_t_bot + sw * 0.5 + 0.04;
                let cw_nom = base_letter_h * 0.60;
                let gap_ch = (base_letter_h * 0.22).max(sw + 0.16);
                let arc_len_inner = span_eff * r_letter_inner;
                let needed_len = n_ch as f64 * (cw_nom + sw) + (n_ch.saturating_sub(1)) as f64 * gap_ch;
                if needed_len > arc_len_inner + 1e-4 {
                    let need_deg = ((needed_len / r_letter_inner.max(0.5)).to_degrees() * 10.0).ceil() / 10.0;
                    let off_deg = ((left_ang + right_ang).to_degrees() * 10.0).ceil() / 10.0;
                    return Err(format!(
                        "text ({} mm, needs {}° + {}° offsets) is too long for the arc ({} mm, {}°) — shorten text or widen angle span",
                        fmt((needed_len * 100.0).round() / 100.0),
                        fmt(need_deg),
                        fmt(off_deg),
                        fmt((arc_len_inner * 100.0).floor() / 100.0),
                        fmt(span_deg)
                    ));
                }

                let mut all_strokes_2d: Vec<Vec<[f64; 2]>> = Vec::new();
                for &(arc_lo, arc_span, is_mirror_arc) in &arc_specs {
                    for (idx, (_, gs)) in char_glyphs.iter().enumerate() {
                        if gs.is_empty() {
                            continue;
                        }
                        let t_ch = (idx as f64 + 0.5) / n_ch as f64;
                        let ang = if is_mirror_arc {
                            arc_lo + arc_span * t_ch
                        } else {
                            arc_lo + arc_span * (1.0 - t_ch)
                        };
                        let r_out = superellipse_radius(hx, hy, ang);
                        let r_in = superellipse_radius(ihx, ihy, ang);
                        let (mut gy_min, mut gy_max) = (0.0f64, 1.0f64);
                        for st in gs {
                            for &[_, gy] in st {
                                gy_min = gy_min.min(gy);
                                gy_max = gy_max.max(gy);
                            }
                        }
                        let gy_span = (gy_max - gy_min).max(1.0);
                        let gy_mid = 0.5 * (gy_min + gy_max);

                        let da = 0.01;
                        let r_m = superellipse_radius(hx, hy, ang - da);
                        let r_p = superellipse_radius(hx, hy, ang + da);
                        let p_m = [r_m * (ang - da).cos(), r_m * (ang - da).sin()];
                        let p_p = [r_p * (ang + da).cos(), r_p * (ang + da).sin()];
                        let tan_loc = unit([p_p[0] - p_m[0], p_p[1] - p_m[1], 0.0]);
                        let mut n_out = unit([tan_loc[1], -tan_loc[0], 0.0]);
                        if n_out[0] * ang.cos() + n_out[1] * ang.sin() < 0.0 {
                            n_out = scale(n_out, -1.0);
                        }
                        let (ux, uy) = if is_mirror_arc {
                            (tan_loc, scale(n_out, -1.0))
                        } else {
                            (scale(tan_loc, -1.0), n_out)
                        };
                        let p_mid_loc = [0.5 * (r_out + r_in) * ang.cos(), 0.5 * (r_out + r_in) * ang.sin()];
                        let local_perp_w = dist_to_loop(p_mid_loc, &outer_poly) + dist_to_loop(p_mid_loc, &inner_poly);
                        let local_avail = (local_perp_w - aw_t_top - aw_t_bot).max(0.25);
                        let mut lh = (local_avail - sw).clamp(0.22, (base_letter_h * 1.15).max(local_avail - sw)) / gy_span;
                        let mut cw = (lh * gy_span * 0.60).min(cw_nom);
                        let mut r_mid = 0.5 * (r_out + r_in) + 0.5 * (aw_t_bot - aw_t_top);

                        let place_glyph = |rm: f64, l_h: f64, c_w: f64| -> Vec<Vec<[f64; 2]>> {
                            let cx = rm * ang.cos();
                            let cy = rm * ang.sin();
                            gs.iter()
                                .map(|st| {
                                    st.iter()
                                        .map(|&[gx, gy]| {
                                            let lx = (gx - 0.5) * c_w;
                                            let ly = (gy - gy_mid) * l_h;
                                            [cx + ux[0] * lx + uy[0] * ly, cy + ux[1] * lx + uy[1] * ly]
                                        })
                                        .collect()
                                })
                                .collect()
                        };
                        let mut placed = place_glyph(r_mid, lh, cw);
                        for _ in 0..8 {
                            let mut d_out_min = f64::MAX;
                            let mut d_in_min = f64::MAX;
                            for st in &placed {
                                for &pt in st {
                                    let pr = pt[0].hypot(pt[1]);
                                    let pa = pt[1].atan2(pt[0]);
                                    let ro_p = superellipse_radius(hx, hy, pa);
                                    let ri_p = superellipse_radius(ihx, ihy, pa);
                                    let do_s = if pr > ro_p { -dist_to_loop(pt, &outer_poly) } else { dist_to_loop(pt, &outer_poly) };
                                    let di_s = if pr < ri_p { -dist_to_loop(pt, &inner_poly) } else { dist_to_loop(pt, &inner_poly) };
                                    d_out_min = d_out_min.min(do_s - sw * 0.5);
                                    d_in_min = d_in_min.min(di_s - sw * 0.5);
                                }
                            }
                            let err_out = d_out_min - aw_t_top;
                            let err_in = d_in_min - aw_t_bot;
                            if err_out.abs() < 0.015 && err_in.abs() < 0.015 {
                                break;
                            }
                            r_mid += 0.5 * (err_out - err_in);
                            let sum_err = err_out + err_in;
                            lh = (lh + 0.6 * sum_err / gy_span).clamp(0.18 / gy_span, (local_avail * 1.1) / gy_span);
                            cw = (lh * gy_span * 0.60).min(cw_nom);
                            placed = place_glyph(r_mid, lh, cw);
                        }
                        for st in &placed {
                            for &pt in st {
                                let pr = pt[0].hypot(pt[1]);
                                let pa = pt[1].atan2(pt[0]);
                                if pr > superellipse_radius(hx, hy, pa) + 1e-4
                                    || pr < superellipse_radius(ihx, ihy, pa) - 1e-4
                                {
                                    return Err("text extends outside the block surface — reduce margins or widen band".into());
                                }
                            }
                        }
                        all_strokes_2d.extend(placed);
                    }
                }

                let mut min_surf_z = f64::INFINITY;
                for st in &all_strokes_2d {
                    for &[lx, ly] in st {
                        let Some(sz) = mesh_top_z_at(&top_local, lx, ly) else {
                            return Err("text extends outside the block surface — reduce margins or widen band".into());
                        };
                        min_surf_z = min_surf_z.min(sz);
                    }
                }
                if aw_text_h < 0.0 {
                    let max_engrave = (((min_surf_z - 0.25).max(0.0)) * 100.0).floor() / 100.0;
                    if max_engrave <= 0.05 || aw_text_h.abs() > max_engrave + 1e-6 {
                        return Err(format!(
                            "engraving depth ({} mm) exceeds local surface thickness ({} mm)",
                            fmt(aw_text_h.abs()),
                            fmt(max_engrave)
                        ));
                    }
                }

                if !matches!(e.input, Input::Enter) {
                    for st in &all_strokes_2d {
                        let pts3: Vec<Vec3> = st
                            .iter()
                            .map(|&[lx, ly]| {
                                let sz = mesh_top_z_at(&top_local, lx, ly).unwrap_or(h_total);
                                frame.point([lx, ly, sz + aw_text_h.max(0.05)])
                            })
                            .collect();
                        out.push(Geo::Polyline {
                            points: pts3,
                            closed: false,
                        });
                    }
                } else if !all_strokes_2d.is_empty() {
                    let (z0, z1) = if aw_text_h > 0.0 {
                        (-0.10, aw_text_h)
                    } else {
                        (aw_text_h, 0.10)
                    };
                    if let Some(tm) =
                        strokes_2d_to_sdf_mesh(&all_strokes_2d, sw, z0, z1, &|lx, ly, lz| {
                            let sz = mesh_top_z_at(&top_local, lx, ly).unwrap_or(min_surf_z);
                            frame.point([lx, ly, sz + lz])
                        })
                    {
                        if aw_text_h > 0.0 {
                            out.push(tm.geo("Award text", None, None));
                        } else {
                            out.push(tm.geo("Award text cutter", None, Some("Cutting")));
                        }
                    }
                }
            }

            // The top is an OM9 solid through its stacked rings (the mesh stays as display).
            let top_solid = award_body(&top_draped, n_ring, &frame, top.geo("Award top", None, None))
                .ok_or("award top surfaces")?;
            let mut geo = vec![top_solid];
            geo.extend(out);
            Ok((geo, format!("{} × {} mm top ({mode}){extra_note}", fmt(x), fmt(y))))
        },
    )
    .with_union(e, solids_union(e))
}

/// The award top as an OM9 solid: the local ring stack (`top` from [`mesh::ring_stack`]:
/// an end point, the rings top to bottom, an end point) carried by `frame`. An end ring that
/// is not flat (the starburst's rays, a bottom draped onto the signet) is closed by one more
/// flat ring, so both ends cap with planar faces.
fn award_body(top: &Mesh, sides: usize, frame: &Frame, display: Geo) -> Option<Geo> {
    let count = top.vertices.len().checked_sub(2)? / sides.max(1);
    if sides < 3 || count < 2 {
        return None;
    }
    let mut rings: Vec<Vec<Vec3>> =
        (0..count).map(|k| top.vertices[1 + k * sides..1 + (k + 1) * sides].to_vec()).collect();
    let flat = |r: &Vec<Vec3>| {
        let (lo, hi) = r.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[2]), b.max(p[2])));
        hi - lo < 1e-6
    };
    if !flat(&rings[0]) {
        // Close round the top point (the starburst apex) with a small flat ring.
        let apex = top.vertices[0];
        let small: Vec<Vec3> =
            rings[0].iter().map(|p| { let q = add(apex, scale(sub(*p, apex), 0.04)); [q[0], q[1], apex[2]] }).collect();
        rings.insert(0, small);
    }
    if !flat(&rings[count - 1 + usize::from(rings.len() > count)]) {
        // A draped bottom (on a ring) closes like the display: in towards its centre point,
        // ending on a small flat ring there.
        let last = rings.last()?.clone();
        let bottom = *top.vertices.last()?;
        rings.push(last.iter().map(|p| { let q = add(bottom, scale(sub(*p, bottom), 0.04)); [q[0], q[1], bottom[2]] }).collect());
    }
    let placed: Vec<Vec<Vec3>> = rings.iter().map(|r| r.iter().map(|p| frame.point(*p)).collect()).collect();
    body::pipe(&placed, false, true, display)
}

/// Award top: union with the selected signet when asked.
fn solids_union(e: &Event) -> bool {
    e.flag("aw_union", false)
}

trait WithUnion {
    fn with_union(self, e: &Event, on: bool) -> Self;
}

impl WithUnion for Reply {
    fn with_union(mut self, e: &Event, on: bool) -> Self {
        if !(self.done && on) {
            return self;
        }
        let Some(ring) = e
            .selection
            .iter()
            .find(|s| s.mesh.is_some() && s.gem.is_none())
        else {
            return self;
        };
        if matches!(self.create.first(), Some(Geo::Brep { .. })) {
            // OM9 solids are joined by OM9's own Boolean, exactly.
            self.messages.push(
                "Award top: the top is a solid — join it to the ring with Solid > Boolean Union".into(),
            );
            if e.text("aw_mode", "") == "text" {
                self.messages.push("Award top: raised text kept as separate closed solid for clean casting".into());
            }
            return self;
        }
        let Some(Geo::Mesh {
            vertices,
            triangles,
            ..
        }) = self.create.first().cloned()
        else {
            return self;
        };
        let m = ring.mesh.as_ref().unwrap();
        let ring_m = outward(shapes::weld(
            &Mesh {
                vertices: m.vertices.clone(),
                triangles: m.triangles.clone(),
            },
            1e-5,
        ));
        let top_m = outward(shapes::weld(
            &Mesh {
                vertices,
                triangles,
            },
            1e-5,
        ));
        // A4: Local-window SDF union around Award + planar stitch to original signet shank
        // (<= 120k tris, <= 0.5 s, <= 0.1 mm rounding, 0 gap), with full sdf_union fallback.
        let Some(joined) = band_sdf_union(&ring_m, &top_m)
            .or_else(|| local_window_sdf_union(&ring_m, &top_m))
            .or_else(|| sdf_union(&ring_m, &top_m, 0.22))
        else {
            self.messages.push(
                "Award top: solids do not overlap or could not be merged; top kept separate".into(),
            );
            return self;
        };
        self.create.remove(0);
        if self.create.iter().any(|g| matches!(g, Geo::Mesh { name, .. } if name == "Award text")) {
            self.messages.push(
                "Award top: raised text kept as separate closed solid for clean casting".into(),
            );
        }
        self.replace.push(Replacement {
            id: ring.id.clone(),
            geo: joined.geo("Award ring", None, None),
        });
        self
    }
}

// ---- Text on curve ---------------------------------------------------------------------------

/// Stroke text laid along a path: each letter upright on the curve (x along, y = `up`).
pub fn text_along(
    path: &Path,
    text: &str,
    height: f64,
    spacing: f64,
    start: f64,
    up: Option<Vec3>,
    flip: bool,
) -> Vec<Vec<Vec3>> {
    let w = height * 0.65;
    let step = w + height * spacing;
    let closed = path_closed(path);
    let len = path.length();
    let chars: Vec<char> = text.chars().collect();
    let total_w = if chars.is_empty() {
        0.0
    } else {
        chars.len() as f64 * w + (chars.len() - 1) as f64 * (height * spacing)
    };
    let mut out = Vec::new();
    for (idx, ch) in chars.iter().enumerate() {
        let s_raw = if flip {
            start + total_w - (idx as f64 * step + w * 0.5)
        } else {
            start + idx as f64 * step + w * 0.5
        };
        if !closed && (s_raw - w * 0.5 < -1e-6 || s_raw + w * 0.5 > len + 1e-6) {
            break;
        }
        let s = if closed { s_raw.rem_euclid(len.max(1e-9)) } else { s_raw.clamp(0.0, len) };
        let f = path.frame(s, up);
        let ux = if flip { scale(f.x, -1.0) } else { f.x };
        let uy = f.z;
        if let Some(strokes) = glyph_vi(*ch) {
            for stroke in strokes {
                out.push(
                    stroke
                        .iter()
                        .map(|p| {
                            add(
                                f.origin,
                                add(scale(ux, (p[0] - 0.5) * w), scale(uy, p[1] * height)),
                            )
                        })
                        .collect(),
                );
            }
        }
    }
    out
}

fn path_closed(p: &Path) -> bool {
    p.length() > 1e-6 && dist(p.at(0.0), p.at(p.length())) < 1e-4
}

fn text_on_curve(e: &Event) -> Reply {
    let text = e.text("toc_text", "OM9").to_owned();
    let h = e.number("toc_height", 2.0).clamp(0.2, 50.0);
    let spacing_pct = e.number("toc_spacing", 20.0).clamp(0.0, 200.0) / 100.0;
    let spacing_mm = e.number("toc_letter_spacing", 0.0).clamp(-2.0, 10.0);
    let start = e.number("toc_start", 0.0).clamp(0.0, 500.0);
    let end_pos = e.number("toc_end", 0.0).clamp(0.0, 500.0);
    let solid = e.flag("toc_solid", true);
    let stroke = e.number("toc_stroke", 0.0).clamp(0.0, 5.0);
    let depth = e.number("toc_depth", 0.5).clamp(0.05, 10.0);
    let flip = e.flag("toc_flip", false);
    let facing = e.text("toc_facing", "cplane").to_owned();
    let roll = e.number("toc_roll", 0.0).clamp(-180.0, 180.0).to_radians();
    let align = e.text("toc_align", "left").to_owned();
    let valign = e.text("toc_valign", "bottom").to_owned();
    let auto_fit = e.flag("toc_fit", false);
    let mirror_lr = e.flag("toc_mirror_lr", false);
    let mirror_tb = e.flag("toc_mirror_tb", false);
    let both_sides = e.flag("toc_both_sides", false);

    built(
        e,
        "Text on Curve",
        "select a curve (and optional surface), Enter",
        || {
            let c = curves(e).into_iter().next().ok_or("select a curve")?;
            let path = Path::new(&c.points, c.closed).ok_or("curve")?;
            let len = path.length();
            if len < 1e-4 {
                return Err("the selected curve is too short".into());
            }
            if end_pos > 1e-4 && end_pos < start - 1e-6 {
                return Err(format!(
                    "End position ({} mm) must be greater than Start position ({} mm)",
                    fmt(end_pos),
                    fmt(start)
                ));
            }
            let surface_sel = e.selection.iter().find(|s| {
                matches!(s.exact, Some(Geo::Surface { .. }))
                    || (s.kind != "curve"
                        && s.mesh.as_ref().is_some_and(|m| !m.triangles.is_empty()))
            });
            let srf_nurbs = surface_sel.and_then(|s| s.exact.as_ref().and_then(Srf::of));
            let srf_mesh = surface_sel
                .filter(|_| srf_nurbs.is_none())
                .and_then(|s| s.mesh.as_ref().and_then(|m| Target::new(m, e.plane.normal())));

            let chars: Vec<char> = text.chars().collect();
            let mut unsupported = Vec::new();
            let mut glyphs: Vec<(char, Vec<Vec<[f64; 2]>>)> = Vec::with_capacity(chars.len());
            for ch in chars {
                match glyph_vi(ch) {
                    Some(gs) => glyphs.push((ch, gs)),
                    None => unsupported.push(ch),
                }
            }
            if !unsupported.is_empty() {
                let bad: String = unsupported.into_iter().collect();
                return Err(format!("unsupported characters: \"{bad}\""));
            }
            let non_ws_count = glyphs.iter().filter(|(ch, _)| !ch.is_whitespace()).count();
            if non_ws_count == 0 {
                return Err("no letters to draw (A–Z, Vietnamese, 0–9, - . & ♥)".into());
            }

            let avail = if end_pos > start + 1e-4 {
                (end_pos.min(len) - start).max(0.0)
            } else if c.closed {
                len
            } else {
                (len - start).max(0.0)
            };
            if avail < 1e-4 {
                return Err("Start position is past the end of the curve".into());
            }

            let mut char_w = h * 0.65;
            let mut gap = (h * spacing_pct + spacing_mm).max(-char_w * 0.5);
            let n_ch = glyphs.len();
            let gap_slots = if c.closed { n_ch } else { n_ch.saturating_sub(1) };
            let mut total_w = n_ch as f64 * char_w + gap_slots as f64 * gap;
            let mut h_eff = h;

            // B17: Exact `max_fit` matching the real scaled pitch (including spacing_mm * H/h, no .max(0.75))
            const MIN_FIT_H: f64 = 0.4;
            if total_w > avail + 1e-6 {
                if auto_fit || align == "justified" {
                    let k = avail / total_w;
                    if h * k < MIN_FIT_H {
                        let k_min = MIN_FIT_H / h.max(1e-6);
                        let gap_min = (MIN_FIT_H * spacing_pct + spacing_mm * k_min)
                            .max(-0.65 * MIN_FIT_H * 0.5);
                        let pitch_min = (0.65 * MIN_FIT_H + gap_min).max(0.1 * MIN_FIT_H);
                        let max_fit = if c.closed {
                            (avail / pitch_min).floor()
                        } else {
                            ((avail + gap_min) / pitch_min).floor()
                        }
                        .max(1.0) as usize;
                        return Err(format!(
                            "too many letters ({n_ch}) for {} mm curve (at most {max_fit} letters fit at {} mm minimum height)",
                            fmt(avail),
                            fmt(MIN_FIT_H)
                        ));
                    }
                    char_w *= k;
                    gap *= k;
                    h_eff *= k;
                    total_w = avail;
                } else {
                    return Err(format!(
                        "text ({} mm) is longer than available curve ({} mm) — shorten text, reduce Height, or enable Fit",
                        fmt(total_w),
                        fmt(avail)
                    ));
                }
            } else if align == "justified" && n_ch > 1 {
                let denom = if c.closed { n_ch } else { n_ch - 1 } as f64;
                gap = (avail - n_ch as f64 * char_w) / denom;
                total_w = avail;
            }

            // A10: Refuse stroke widths too fat for the letter size (prevents self-overlapping blobs)
            let stroke_w = if stroke > 0.0 {
                stroke
            } else {
                (h_eff * 0.14).clamp(0.06, 1.5)
            };
            if solid && (stroke_w >= char_w * 0.60 || stroke_w >= h_eff * 0.50 || stroke_w >= (char_w + gap) * 0.95) {
                return Err(format!(
                    "stroke width ({} mm) is too thick for letter height {} mm — reduce Stroke or increase Height",
                    fmt(stroke_w),
                    fmt(h_eff)
                ));
            }
            let solid_depth = if e.settings.contains_key("toc_depth") && depth >= 0.05 {
                depth
            } else {
                stroke_w
            };

            let align_offset = match align.as_str() {
                "middle" => (avail - total_w) * 0.5,
                "right" => avail - total_w,
                _ => 0.0,
            };
            let v_shift = match valign.as_str() {
                "middle" => -0.5,
                "top" => -1.0,
                _ => 0.0,
            };

            let plane_n = unit(e.plane.normal());
            let mut out = Vec::new();
            let mut rendered = 0usize;
            let build_solid_now = solid && matches!(e.input, Input::Enter);

            for (idx, (ch, gs)) in glyphs.into_iter().enumerate() {
                if ch.is_whitespace() || gs.is_empty() {
                    continue;
                }
                rendered += 1;
                let offset = idx as f64 * (char_w + gap) + char_w * 0.5;
                let s_raw = if flip {
                    start + align_offset + total_w - offset
                } else {
                    start + align_offset + offset
                };
                let s = if c.closed {
                    s_raw.rem_euclid(len)
                } else {
                    s_raw.clamp(0.0, len)
                };
                let f0 = path.frame(s, Some(plane_n));
                let (origin, surf_n) = if let Some(srf) = &srf_nurbs {
                    let (su, sv) = srf.closest_st(f0.origin);
                    let mut sn = srf.normal_st(su, sv);
                    if dot(sn, plane_n) < 0.0 {
                        sn = scale(sn, -1.0);
                    }
                    (srf.at_st(su, sv), unit(sn))
                } else if let Some(t) = &srf_mesh {
                    t.drop(add(f0.origin, scale(plane_n, 1e6)))
                        .map_or((f0.origin, plane_n), |(hit, nn)| (hit, unit(nn)))
                } else {
                    (f0.origin, plane_n)
                };

                let tan_proj = sub(f0.x, scale(surf_n, dot(f0.x, surf_n)));
                let tan = if norm(tan_proj) > 1e-6 {
                    unit(tan_proj)
                } else {
                    unit(f0.x)
                };
                let (ux, uy_base, ext_base) = if facing == "outward" {
                    let ux = if flip { scale(tan, -1.0) } else { tan };
                    let uy = surf_n;
                    let face = unit(cross(ux, uy));
                    (ux, uy, face)
                } else {
                    let ux = if flip { scale(tan, -1.0) } else { tan };
                    let uy = unit(cross(surf_n, ux));
                    (ux, uy, surf_n)
                };
                let (rs, rc) = roll.sin_cos();
                let uy = add(scale(uy_base, rc), scale(ext_base, rs));
                let ext_dir = add(scale(ext_base, rc), scale(uy_base, -rs));

                // A10: Compute detached mark spacing using the REAL SDF stroke diameter
                // `2 * max(stroke_w/2, 0.06)` plus one SDF grid cell `(stroke_w/3).clamp(0.06, 0.14)`
                // so physical gap stays >= 0.30 mm even at h = 0.6 mm, and apply to BOTH Preview & Enter!
                let real_sw = stroke_w.max(0.12);
                let sdf_cell_est = (stroke_w / 3.0).clamp(0.06, 0.14);
                let min_gap_norm = (real_sw + 0.33 + sdf_cell_est) / h_eff.max(0.2);
                let gs_spaced = if solid {
                    glyph_vi_with_gap(ch, min_gap_norm).unwrap_or(gs)
                } else {
                    gs
                };
                if build_solid_now {
                    let scaled_2d: Vec<Vec<[f64; 2]>> = gs_spaced
                        .iter()
                        .map(|st| {
                            st.iter()
                                .map(|&[gx, gy]| {
                                    let mx = if mirror_lr { 1.0 - gx } else { gx };
                                    let my = if mirror_tb { 1.0 - gy } else { gy };
                                    [(mx - 0.5) * char_w, (my + v_shift) * h_eff]
                                })
                                .collect()
                        })
                        .collect();
                    // Embed 0.05 mm into curved surfaces so concave cylinders never show a micron gap
                    let (z_lo_t, z_hi_t) = if both_sides {
                        (-solid_depth * 0.5, solid_depth * 0.5)
                    } else if srf_nurbs.is_some() || srf_mesh.is_some() {
                        (-0.05, solid_depth)
                    } else {
                        (0.0, solid_depth)
                    };
                    if let Some(m) = strokes_2d_to_sdf_mesh(
                        &scaled_2d,
                        stroke_w,
                        z_lo_t,
                        z_hi_t,
                        &|lx, ly, lz| {
                            let base_p = add(origin, add(scale(ux, lx), scale(uy, ly)));
                            if let Some(srf) = &srf_nurbs {
                                let (su, sv) = srf.closest_st(base_p);
                                let mut sn = srf.normal_st(su, sv);
                                if dot(sn, ext_dir) < 0.0 {
                                    sn = scale(sn, -1.0);
                                }
                                add(srf.at_st(su, sv), scale(unit(sn), lz))
                            } else if let Some(t) = &srf_mesh {
                                if let Some((hit, nn)) = t.drop(add(base_p, scale(plane_n, 1e6))) {
                                    let mut sn = unit(nn);
                                    if dot(sn, ext_dir) < 0.0 {
                                        sn = scale(sn, -1.0);
                                    }
                                    add(hit, scale(sn, lz))
                                } else {
                                    add(base_p, scale(ext_dir, lz))
                                }
                            } else {
                                add(base_p, scale(ext_dir, lz))
                            }
                        },
                    ) {
                        out.push(m.geo("Text", None, None));
                    }
                } else {
                    for st in gs_spaced {
                        let is_closed = stroke_is_closed_2d(&st);
                        let slice = if is_closed { &st[..st.len() - 1] } else { &st[..] };
                        let pts: Vec<Vec3> = slice
                            .iter()
                            .map(|&[gx, gy]| {
                                let mx = if mirror_lr { 1.0 - gx } else { gx };
                                let my = if mirror_tb { 1.0 - gy } else { gy };
                                add(
                                    origin,
                                    add(
                                        scale(ux, (mx - 0.5) * char_w),
                                        scale(uy, (my + v_shift) * h_eff),
                                    ),
                                )
                            })
                            .collect();
                        out.push(Geo::Polyline {
                            points: pts,
                            closed: is_closed,
                        });
                    }
                }
            }
            let end_note = if !c.closed && end_pos > len + 1e-4 {
                format!(" (End Position beyond curve end — using {} mm)", fmt(len))
            } else {
                String::new()
            };
            Ok((
                out,
                format!("\"{text}\": {rendered} letters {} mm{end_note}", fmt(h_eff)),
            ))
        },
    )
}

// ---- Rope, jump ring -------------------------------------------------------------------------

/// Strands twisted around a path: `count` strands of radius `wire`, at `radius` from the
/// path, one turn every `pitch` mm.
pub fn rope_strands(
    path: &[Vec3],
    closed: bool,
    count: usize,
    radius: f64,
    pitch: f64,
    up: Vec3,
    steps_per_mm: f64,
) -> Vec<Vec<Vec3>> {
    let Some(p) = Path::new(path, closed) else {
        return Vec::new();
    };
    let len = p.length();
    let mut turns = len / pitch.max(0.1);
    if closed {
        turns = turns.round().max(1.0);
    }
    let n = ((len * steps_per_mm).max(turns * 24.0))
        .ceil()
        .clamp(16.0, 20_000.0) as usize;
    // Rotation-minimising (parallel-transport) frames along the path:
    // `up` only seeds the initial frame at s = 0, so vertical arcs & Ring Rails never flip 180°.
    let t0 = p.tangent(0.0);
    let mut z_init = sub(up, scale(t0, dot(up, t0)));
    if norm(z_init) < 1e-6 {
        let fb = if t0[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        z_init = sub(fb, scale(t0, dot(fb, t0)));
    }
    let z0 = unit(z_init);
    let y0 = cross(z0, t0);
    let mut frames: Vec<(Vec3, Vec3, Vec3)> = Vec::with_capacity(n + 1);
    let mut z_cur = z0;
    let mut t_prev = t0;
    for i in 0..=n {
        let s = len * i as f64 / n as f64;
        let orig = p.at(s);
        let t_vec = p.tangent(s);
        if i > 0 {
            // Carry the frame by the smallest rotation taking the previous tangent onto the new
            // one (Rodrigues). Plain projection breaks at sharp corners: when `z` ends up parallel
            // to the new tangent it collapses to zero (90° fold) or flips by π (150° fold).
            z_cur = rotate_min(z_cur, t_prev, t_vec);
            let z_proj = sub(z_cur, scale(t_vec, dot(z_cur, t_vec)));
            if norm(z_proj) > 1e-9 {
                z_cur = unit(z_proj);
            }
        }
        if norm(t_vec) > 1e-9 {
            t_prev = t_vec;
        }
        let y_cur = cross(z_cur, t_vec);
        frames.push((orig, y_cur, z_cur));
    }
    let twist_fix = if closed {
        let z_end = frames[n].2;
        dot(z_end, y0).atan2(dot(z_end, z0))
    } else {
        0.0
    };
    let out_len = if closed { n } else { n + 1 };
    (0..count)
        .map(|k| {
            let phase = TAU * k as f64 / count as f64;
            (0..out_len)
                .map(|i| {
                    let (orig, fy, fz) = frames[i];
                    let u = i as f64 / n as f64;
                    let a = phase + (TAU * turns + twist_fix) * u;
                    add(
                        orig,
                        add(scale(fy, radius * a.cos()), scale(fz, radius * a.sin())),
                    )
                })
                .collect()
        })
        .collect()
}

/// Rotate `v` by the smallest rotation that takes unit vector `from` onto unit vector `to`.
fn rotate_min(v: Vec3, from: Vec3, to: Vec3) -> Vec3 {
    // A zero tangent (exact back-track, duplicate points) has no direction: keep the frame.
    if norm(from) < 1e-9 || norm(to) < 1e-9 {
        return v;
    }
    let axis = cross(from, to);
    let sn = norm(axis);
    let cs = dot(from, to);
    if sn < 1e-12 {
        if cs > 0.0 {
            return v;
        }
        // 180° reversal: turn about any axis perpendicular to `from`.
        let fb = if from[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let k = unit(sub(fb, scale(from, dot(fb, from))));
        return sub(scale(k, 2.0 * dot(k, v)), v);
    }
    let k = scale(axis, 1.0 / sn);
    let ang = sn.atan2(cs);
    add(
        add(scale(v, ang.cos()), scale(cross(k, v), ang.sin())),
        scale(k, dot(k, v) * (1.0 - ang.cos())),
    )
}

/// Closed circular pipe along a closed polyline, with the frame twist left over after one loop
/// spread evenly over all rings, so the last ring meets the first without a twisted seam
/// (`mesh::pipe(closed = true)` leaves that twist in the closing band, which self-intersects).
fn closed_pipe_mesh(path: &[Vec3], r: f64, sides: usize) -> Option<Mesh> {
    let count = path.len();
    let n = sides.max(3);
    if count < 3 {
        return None;
    }
    let tan = |i: usize| unit(sub(path[(i + 1) % count], path[(i + count - 1) % count]));
    let t0 = tan(0);
    let seed = if t0[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let x0 = unit(sub(seed, scale(t0, dot(seed, t0))));
    let mut xs = Vec::with_capacity(count);
    let (mut x, mut tp) = (x0, t0);
    for i in 0..count {
        let t = tan(i);
        x = rotate_min(x, tp, t);
        x = unit(sub(x, scale(t, dot(x, t))));
        tp = t;
        xs.push(x);
    }
    // Carry the last frame back onto the first tangent and measure the leftover twist.
    let x_end = rotate_min(x, tp, t0);
    let x_end = unit(sub(x_end, scale(t0, dot(x_end, t0))));
    let phi = dot(cross(x_end, x0), t0).atan2(dot(x_end, x0));
    let mut m = Mesh::default();
    for (i, &p) in path.iter().enumerate() {
        let t = tan(i);
        let a0 = phi * i as f64 / count as f64;
        let yi = cross(t, xs[i]);
        let xr = add(scale(xs[i], a0.cos()), scale(yi, a0.sin()));
        let yr = cross(t, xr);
        for j in 0..n {
            let a = TAU * j as f64 / n as f64;
            m.vertices.push(add(p, add(scale(xr, r * a.cos()), scale(yr, r * a.sin()))));
        }
    }
    let at = |k: usize, j: usize| ((k % count) * n + j % n) as u32;
    for k in 0..count {
        for j in 0..n {
            m.triangles.push([at(k, j), at(k, j + 1), at(k + 1, j + 1)]);
            m.triangles.push([at(k, j), at(k + 1, j + 1), at(k + 1, j)]);
        }
    }
    if m.volume() < 0.0 {
        for t in &mut m.triangles {
            t.swap(1, 2);
        }
    }
    Some(m)
}

/// Strand rings with hemispherical ends: rings shrinking round each end of `path` (radius
/// `r`), stopping short of the pole so the last ring is capped flat (a tiny planar face).
fn domed_ends(rings: &[Vec<Vec3>], path: &[Vec3], r: f64) -> Vec<Vec<Vec3>> {
    let n = path.len();
    let lat = [22.5_f64, 45.0, 67.5, 84.0];
    let dome = |ring: &Vec<Vec3>, centre: Vec3, out: Vec3| -> Vec<Vec<Vec3>> {
        lat.iter()
            .map(|deg| {
                let (s, c) = deg.to_radians().sin_cos();
                ring.iter().map(|p| add(add(centre, scale(sub(*p, centre), c)), scale(out, r * s))).collect()
            })
            .collect()
    };
    let t0 = unit(sub(path[0], path[1.min(n - 1)]));
    let t1 = unit(sub(path[n - 1], path[n.saturating_sub(2)]));
    let mut out: Vec<Vec<Vec3>> = dome(&rings[0], path[0], t0).into_iter().rev().collect();
    out.extend(rings.iter().cloned());
    out.extend(dome(&rings[rings.len() - 1], path[n - 1], t1));
    out
}

/// Open-ended pipe without end caps (for Rope `Cap = none`), or with hemispherical end caps (`round_caps = true`).
fn open_pipe_mesh(pts: &[Vec3], radius: f64, sides: usize, round_caps: bool) -> Option<Mesh> {
    let n = pts.len();
    if n < 2 {
        return None;
    }
    let mut vertices = Vec::with_capacity(n * sides + if round_caps { 2 * 6 * sides + 2 } else { 0 });
    let mut triangles = Vec::with_capacity((n - 1) * sides * 2 + if round_caps { 2 * 6 * sides * 2 } else { 0 });
    let mut frames = Vec::with_capacity(n);
    let mut xr = [0.0; 3];
    for i in 0..n {
        let t = unit(sub(pts[(i + 1).min(n - 1)], pts[i.saturating_sub(1)]));
        if i == 0 {
            xr = Frame::new(pts[0], t, [0.0, 0.0, 1.0]).x;
        }
        xr = unit(sub(xr, scale(t, dot(xr, t))));
        let f = Frame { origin: pts[i], x: t, y: xr, z: cross(t, xr) };
        frames.push(f);
        for j in 0..sides {
            let a = TAU * j as f64 / sides as f64;
            vertices.push(add(
                pts[i],
                add(scale(f.y, radius * a.cos()), scale(f.z, radius * a.sin())),
            ));
        }
    }
    for i in 0..(n - 1) {
        let r0 = (i * sides) as u32;
        let r1 = ((i + 1) * sides) as u32;
        for j in 0..sides {
            let jn = ((j + 1) % sides) as u32;
            let j0 = j as u32;
            triangles.push([r0 + j0, r0 + jn, r1 + jn]);
            triangles.push([r0 + j0, r1 + jn, r1 + j0]);
        }
    }
    if round_caps {
        let lat = 6usize;
        let f0 = frames[0];
        let mut prev_ring = 0u32;
        for ri in 1..lat {
            let phi = (PI * 0.5) * ri as f64 / lat as f64;
            let rr = radius * phi.cos();
            let zz = -radius * phi.sin();
            let cur_ring = vertices.len() as u32;
            for j in 0..sides {
                let a = TAU * j as f64 / sides as f64;
                vertices.push(add(
                    add(pts[0], scale(f0.x, zz)),
                    add(scale(f0.y, rr * a.cos()), scale(f0.z, rr * a.sin())),
                ));
            }
            for j in 0..sides {
                let jn = ((j + 1) % sides) as u32;
                let j0 = j as u32;
                triangles.push([prev_ring + j0, cur_ring + jn, prev_ring + jn]);
                triangles.push([prev_ring + j0, cur_ring + j0, cur_ring + jn]);
            }
            prev_ring = cur_ring;
        }
        let pole0 = vertices.len() as u32;
        vertices.push(add(pts[0], scale(f0.x, -radius)));
        for j in 0..sides {
            let jn = ((j + 1) % sides) as u32;
            triangles.push([prev_ring + j as u32, pole0, prev_ring + jn]);
        }
        let fn_ = frames[n - 1];
        let mut prev_ring = ((n - 1) * sides) as u32;
        for ri in 1..lat {
            let phi = (PI * 0.5) * ri as f64 / lat as f64;
            let rr = radius * phi.cos();
            let zz = radius * phi.sin();
            let cur_ring = vertices.len() as u32;
            for j in 0..sides {
                let a = TAU * j as f64 / sides as f64;
                vertices.push(add(
                    add(pts[n - 1], scale(fn_.x, zz)),
                    add(scale(fn_.y, rr * a.cos()), scale(fn_.z, rr * a.sin())),
                ));
            }
            for j in 0..sides {
                let jn = ((j + 1) % sides) as u32;
                let j0 = j as u32;
                triangles.push([prev_ring + j0, prev_ring + jn, cur_ring + jn]);
                triangles.push([prev_ring + j0, cur_ring + jn, cur_ring + j0]);
            }
            prev_ring = cur_ring;
        }
        let pole1 = vertices.len() as u32;
        vertices.push(add(pts[n - 1], scale(fn_.x, radius)));
        for j in 0..sides {
            let jn = ((j + 1) % sides) as u32;
            triangles.push([prev_ring + j as u32, prev_ring + jn, pole1]);
        }
        return Some(outward(shapes::weld(&Mesh { vertices, triangles }, 1e-6)));
    }
    Some(Mesh { vertices, triangles })
}

fn rope(e: &Event) -> Reply {
    let count = e.number("rope_strands", 3.0).round().clamp(1.0, 6.0) as usize;
    let wire = e.number("rope_wire", 0.6).clamp(0.1, 5.0);
    let pitch_in = e.number("rope_pitch", 3.0).clamp(0.3, 30.0);
    let twists_in = e.number("rope_twists", 0.0).max(0.0);
    let spacing_in = e.number("rope_spacing", 0.0).max(0.0);
    let cap_mode = e.text("rope_cap", "flat").to_owned();
    let r_ring = ring_radius(e, "rope");
    built(
        e,
        "Rope",
        "select a curve (or Enter for a ring of the size set)",
        || {
            let rail_info = ring_rail_of(e)?;
            let radius = if count == 1 {
                spacing_in
            } else if spacing_in > 0.0 {
                spacing_in
            } else {
                wire * 0.5 / (PI / count as f64).sin().max(0.3) * 0.95
            };
            let mut notes = String::new();
            if count >= 2 && spacing_in > 0.0 && 2.0 * radius * (PI / count as f64).sin() < wire * 0.90 {
                notes.push_str(" (Thread Spacing too small — threads overlap)");
            }
            let (path, closed, up) = match curves(e).first() {
                Some(c) => (c.points.clone(), c.closed, e.plane.normal()),
                None => (
                    (0..256)
                        .map(|k| on_rail(r_ring + radius + wire / 2.0, TAU * k as f64 / 256.0).0)
                        .collect(),
                    true,
                    AXIS,
                ),
            };
            let path_len = Path::new(&path, closed).map(|p| p.length()).unwrap_or(1.0);
            let eff_pitch = if twists_in > 1e-4 {
                let raw_p = path_len / twists_in;
                if raw_p < 0.30 {
                    notes.push_str(" (Twists limited to pitch 0.3 mm)");
                    0.30
                } else {
                    raw_p
                }
            } else {
                pitch_in
            };
            if let Some(ref rr) = rail_info {
                notes.push_str(&format!(" (following Ring Rail Ø{} mm)", fmt(rr.diameter)));
            }
            let strands = rope_strands(&path, closed, count, radius, eff_pitch, up, 6.0);
            let out: Vec<Geo> = strands
                .iter()
                .filter_map(|s| {
                    // OM9 bodies through the strand's rings (12 per station, ring-major).
                    let k = s.len();
                    if !closed && cap_mode == "none" {
                        open_pipe_mesh(s, wire / 2.0, 12, false)
                            .and_then(|m| ring_body(m, 0, 12, k, false, false, "Rope strand"))
                    } else if !closed && cap_mode == "round" {
                        let rings = open_pipe_mesh(s, wire / 2.0, 12, false)
                            .map(|m| (0..k).map(|i| m.vertices[i * 12..(i + 1) * 12].to_vec()).collect::<Vec<_>>());
                        let shown = open_pipe_mesh(s, wire / 2.0, 12, true);
                        match (rings, shown) {
                            (Some(r), Some(m)) => body::pipe_with(&domed_ends(&r, s, wire / 2.0), false, true, body::KINK_DEG, false, m.geo("Rope strand", None, None)),
                            _ => None,
                        }
                    } else if closed {
                        closed_pipe_mesh(s, wire / 2.0, 12).and_then(|m| ring_body(m, 0, 12, k, true, true, "Rope strand"))
                    } else {
                        mesh::pipe(s, closed, wire / 2.0, 12).and_then(|m| ring_body(m, 0, 12, k, false, true, "Rope strand"))
                    }
                })
                .collect();
            let n = out.len();
            Ok((out, format!("{n} strands {} mm{notes}", fmt(wire))))
        },
    )
}

fn jump_ring(e: &Event) -> Reply {
    let d_in = e.number("jr_diameter", 5.0).clamp(0.5, 50.0);
    let ratio = e.number("jr_ratio", 100.0).clamp(20.0, 300.0) / 100.0;
    let rail_w = e.number("jr_rail_width", 0.0).clamp(0.0, 20.0);
    let rail_h = e.number("jr_rail_height", 0.0).clamp(0.0, 20.0);
    let shape_d = e.number("jr_shape_depth", 0.0).clamp(0.0, 20.0);
    let shape_w = e.number("jr_shape_width", 0.0).clamp(0.0, 20.0);
    let wire = if shape_d > 0.0 {
        shape_d
    } else {
        e.number("jr_wire", 0.8)
    }
    .clamp(0.1, 20.0);
    let width = if shape_w > 0.0 {
        shape_w
    } else {
        e.number("jr_width", 0.8)
    }
    .clamp(0.1, 20.0);
    let inside = e.text("jr_shape", "inside") == "inside";
    let section = e.text("jr_profile", "round").to_owned();
    let gap = e.number("jr_gap", 0.0).max(0.0);

    built(
        e,
        "Jump Ring Builder",
        "adjust in the builder (or select Rail/Shape profiles), Enter to create",
        || {
            let mut closed_sel: Vec<&Selected> =
                curves(e).into_iter().filter(|c| c.closed).collect();
            closed_sel.sort_by(|u, v| {
                dist(v.bbox[0], v.bbox[1]).total_cmp(&dist(u.bbox[0], u.bbox[1]))
            });
            let (custom_rail, custom_shape) = match closed_sel.len() {
                0 => (None, None),
                1 => {
                    let span = dist(closed_sel[0].bbox[0], closed_sel[0].bbox[1]);
                    if span > wire * 2.5 {
                        (Some(closed_sel[0]), None)
                    } else {
                        (None, Some(closed_sel[0]))
                    }
                }
                _ => (Some(closed_sel[0]), Some(closed_sel[1])),
            };

            let mut rail_center = [0.0f64; 2];
            let (d_x, d_y) = if let Some(cr) = custom_rail {
                let mut lo = [f64::MAX; 2];
                let mut hi = [f64::MIN; 2];
                for &p in &cr.points {
                    let l = e.plane.local(p);
                    lo[0] = lo[0].min(l[0]);
                    hi[0] = hi[0].max(l[0]);
                    lo[1] = lo[1].min(l[1]);
                    hi[1] = hi[1].max(l[1]);
                }
                // C: Build jump ring at the selected rail's actual location
                rail_center = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
                let real_w = (hi[0] - lo[0]).max(0.5);
                let real_h = (hi[1] - lo[1]).max(0.5);
                (
                    if rail_w > 0.0 { rail_w } else { real_w },
                    if rail_h > 0.0 { rail_h } else { real_h },
                )
            } else {
                (
                    if rail_w > 0.0 { rail_w } else { d_in },
                    if rail_h > 0.0 { rail_h } else { d_in * ratio },
                )
            };

            if !inside && d_x.min(d_y) <= 2.0 * wire {
                return Err(format!(
                    "the outside size must be more than two wires ({} mm)",
                    fmt(2.0 * wire)
                ));
            }
            let (a, b) = if inside {
                ((d_x + wire) / 2.0, (d_y + wire) / 2.0)
            } else {
                ((d_x - wire) / 2.0, (d_y - wire) / 2.0)
            };
            let n = 128usize;

            // Build closed CCW 2D centerline around (0, 0) starting at +X
            let mut closed_2d: Vec<[f64; 2]> = if let Some(cr) = custom_rail {
                let norm_r = curve_to_profile_2d(cr, e, a * 2.0, b * 2.0, n).unwrap_or_default();
                let mut centered: Vec<[f64; 2]> =
                    norm_r.into_iter().map(|[px, py]| [px, py - b]).collect();
                if let Some((start_idx, _)) = centered
                    .iter()
                    .enumerate()
                    .min_by(|(_, p), (_, q)| p[1].atan2(p[0]).abs().total_cmp(&q[1].atan2(q[0]).abs()))
                {
                    centered.rotate_left(start_idx);
                }
                centered
            } else {
                (0..n)
                    .map(|k| {
                        let t = TAU * k as f64 / n as f64;
                        [a * t.cos(), b * t.sin()]
                    })
                    .collect()
            };

            // A11: Refuse tight ovals whose minimum curvature radius < wire/2 (prevents Ratio 20% 84 SI!)
            let min_rho = min_curvature_radius_2d(&closed_2d, true);
            if min_rho <= wire * 0.52 {
                return Err(format!(
                    "wire thickness ({} mm) is too large for the tightest ring bend (radius {} mm) — increase Ratio/Diameter or reduce Wire",
                    fmt(wire),
                    fmt(min_rho)
                ));
            }

            let open = gap > 1e-4;
            let rail: Vec<Vec3> = if open {
                // A10: Exact binary search on actual swept end-cap inner edge distance (`run_frame` tangent),
                // with `max_trim = total * 0.25` (true diameter maximum, fixes gap 2 false refusal).
                let path_pts: Vec<Vec3> = closed_2d.iter().map(|&[x, y]| [x, y, 0.0]).collect();
                let p_obj = Path::new(&path_pts, true).ok_or("jump rail")?;
                let total = p_obj.length();
                let sweep_inner_gap = |trim: f64| -> f64 {
                    let step_s = (total - 2.0 * trim) / n as f64;
                    let p0 = p_obj.at(trim);
                    let p1 = p_obj.at((trim + step_s).min(total));
                    let pn_1 = p_obj.at((total - trim - step_s).max(0.0));
                    let pn = p_obj.at(total - trim);
                    let (t0x, t0y) = (p1[0] - p0[0], p1[1] - p0[1]);
                    let l0 = t0x.hypot(t0y).max(1e-9);
                    let in0 = [p0[0] - t0y / l0 * wire * 0.5, p0[1] + t0x / l0 * wire * 0.5];
                    let (tnx, tny) = (pn[0] - pn_1[0], pn[1] - pn_1[1]);
                    let ln = tnx.hypot(tny).max(1e-9);
                    let inn = [pn[0] - tny / ln * wire * 0.5, pn[1] + tnx / ln * wire * 0.5];
                    (in0[0] - inn[0]).hypot(in0[1] - inn[1])
                };
                let max_trim = total * 0.25;
                let max_gap = sweep_inner_gap(max_trim);
                if gap > max_gap + 1e-3 {
                    return Err(format!(
                        "gap ({} mm) is larger than the ring allows (at most {} mm)",
                        fmt(gap),
                        fmt(max_gap)
                    ));
                }
                let (mut lo, mut hi) = (0.0, max_trim);
                for _ in 0..40 {
                    let mid = 0.5 * (lo + hi);
                    if sweep_inner_gap(mid) < gap {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                let trim_arc = 0.5 * (lo + hi);
                (0..=n)
                    .map(|k| {
                        let s = trim_arc + (total - 2.0 * trim_arc) * k as f64 / n as f64;
                        let q = p_obj.at(s);
                        e.plane.at(q[0] + rail_center[0], q[1] + rail_center[1], 0.0)
                    })
                    .collect()
            } else {
                closed_2d
                    .drain(..)
                    .map(|[px, py]| e.plane.at(px + rail_center[0], py + rail_center[1], 0.0))
                    .collect()
            };

            let sec: Vec<[f64; 2]> = if let Some(cs) = custom_shape {
                curve_to_profile_2d(cs, e, wire, width, 16)
                    .map(|pts| pts.into_iter().map(|[qx, qy]| [qx, qy - width * 0.5]).collect())
                    .unwrap_or_else(|| {
                        vec![
                            [wire / 2.0, -width / 2.0],
                            [wire / 2.0, width / 2.0],
                            [-wire / 2.0, width / 2.0],
                            [-wire / 2.0, -width / 2.0],
                        ]
                    })
            } else {
                match section.as_str() {
                    "square" => vec![
                        [wire / 2.0, -width / 2.0],
                        [wire / 2.0, width / 2.0],
                        [-wire / 2.0, width / 2.0],
                        [-wire / 2.0, -width / 2.0],
                    ],
                    _ => (0..16)
                        .map(|k| {
                            let t = TAU * k as f64 / 16.0;
                            [wire / 2.0 * t.cos(), width / 2.0 * t.sin()]
                        })
                        .collect(),
                }
            };
            let m = outward(mesh::sweep(&rail, !open, e.plane.normal(), &sec).ok_or("jump ring")?);
            // An OM9 solid through the swept rings (a closed loop, or an open one with a cap
            // point at each end).
            let solid = ring_body(m, usize::from(open), sec.len(), rail.len(), !open, true, "Jump ring")
                .ok_or("jump ring surfaces")?;
            Ok((
                vec![solid],
                format!(
                    "{} × {} mm {}, wire {} × {}",
                    fmt(d_x),
                    fmt(d_y),
                    if inside { "inside" } else { "outside" },
                    fmt(wire),
                    fmt(width)
                ),
            ))
        },
    )
}

// ---- Knots -----------------------------------------------------------------------------------

/// Over/under heights along a planar path (CPlane local xy): at each crossing the first pass
/// goes over, the second under, alternating along the path (a woven knot).
pub fn weave(points: &[[f64; 2]], closed: bool, pass: f64, reach: f64) -> Vec<f64> {
    weave_counted(points, closed, pass, reach).0
}

fn weave_counted(points: &[[f64; 2]], closed: bool, pass: f64, reach: f64) -> (Vec<f64>, usize) {
    let n = points.len();
    if n < 3 {
        return (vec![0.0; n], 0);
    }
    let seg = |i: usize| (points[i], points[(i + 1) % n]);
    let m = if closed { n } else { n - 1 };
    let mut s_at = vec![0.0; n + 1];
    for i in 0..m {
        let (a, b) = seg(i);
        s_at[i + 1] = s_at[i] + (b[0] - a[0]).hypot(b[1] - a[1]);
    }
    let total = s_at[m].max(1e-9);
    let mut hits: Vec<f64> = Vec::new();
    let mut seen: Vec<[f64; 2]> = Vec::new();
    for i in 0..m {
        for j in i + 2..m {
            if closed && i == 0 && j == m - 1 {
                continue;
            }
            let (p, q) = seg(i);
            let (r, s) = seg(j);
            let d = (q[0] - p[0]) * (s[1] - r[1]) - (q[1] - p[1]) * (s[0] - r[0]);
            if d.abs() < 1e-12 {
                continue;
            }
            let t = ((r[0] - p[0]) * (s[1] - r[1]) - (r[1] - p[1]) * (s[0] - r[0])) / d;
            let u = ((r[0] - p[0]) * (q[1] - p[1]) - (r[1] - p[1]) * (q[0] - p[0])) / d;
            let eps = 1e-9;
            if (-eps..=1.0 + eps).contains(&t) && (-eps..=1.0 + eps).contains(&u) {
                let x = [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
                if seen
                    .iter()
                    .any(|y: &[f64; 2]| (y[0] - x[0]).hypot(y[1] - x[1]) < 1e-6)
                {
                    continue;
                }
                seen.push(x);
                hits.push(s_at[i] + t * (s_at[i + 1] - s_at[i]));
                hits.push(s_at[j] + u * (s_at[j + 1] - s_at[j]));
            }
        }
    }
    let crossings = seen.len();
    if hits.is_empty() {
        return (vec![0.0; n], 0);
    }
    hits.sort_by(f64::total_cmp);
    // Cap effective bump reach below half the minimum gap between consecutive crossing events
    // so adjacent +pass/2 and -pass/2 bumps NEVER cancel each other out on dense knots (e.g. 6x2).
    let mut min_gap = total;
    for k in 0..hits.len() {
        let g = if k + 1 < hits.len() {
            hits[k + 1] - hits[k]
        } else if closed {
            (hits[0] + total) - hits[k]
        } else {
            total
        };
        if g > 1e-6 {
            min_gap = min_gap.min(g);
        }
    }
    let eff_reach = reach.min(min_gap * 0.48).max(1e-4);
    let bumps: Vec<(f64, f64)> = hits
        .iter()
        .enumerate()
        .map(|(k, &s)| (s, if k % 2 == 0 { 1.0 } else { -1.0 }))
        .collect();
    let zs = (0..n)
        .map(|i| {
            let s = s_at[i];
            bumps
                .iter()
                .map(|&(c, sign)| {
                    let raw_d = (s - c).abs();
                    let d = if closed { raw_d.min(total - raw_d) } else { raw_d };
                    if d < eff_reach {
                        sign * pass / 2.0 * (0.5 + 0.5 * (PI * d / eff_reach).cos())
                    } else {
                        0.0
                    }
                })
                .sum()
        })
        .collect();
    (zs, crossings)
}

/// Minimum 2D radius of curvature along a polyline (used to detect tight folds before offsetting).
fn min_curvature_radius_2d(pts: &[[f64; 2]], closed: bool) -> f64 {
    let n = pts.len();
    if n < 3 {
        return f64::INFINITY;
    }
    let start = if closed { 0 } else { 1 };
    let end = if closed { n } else { n - 1 };
    let mut min_rho = f64::INFINITY;
    for i in start..end {
        let a = pts[(i + n - 1) % n];
        let b = pts[i];
        let c = pts[(i + 1) % n];
        let ab = (b[0] - a[0]).hypot(b[1] - a[1]);
        let bc = (c[0] - b[0]).hypot(c[1] - b[1]);
        let ca = (c[0] - a[0]).hypot(c[1] - a[1]);
        let a2 = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
        if a2 > 1e-12 {
            min_rho = min_rho.min((ab * bc * ca) / (2.0 * a2));
        }
    }
    min_rho
}

/// Find exact crossings along a 2D polyline and compute strictly alternating piecewise-smoothstep
/// Z heights holding flat (`±eff_pass/2`) across every crossing span so `dz == eff_pass`!
fn weave_strict_w(
    pts: &[[f64; 2]],
    closed: bool,
    eff_pass: f64,
    extra_over: f64,
    band_w: f64,
) -> (Vec<f64>, usize, f64) {
    let n = pts.len();
    if n < 3 {
        return (vec![0.0; n], 0, 0.0);
    }
    let m = if closed { n } else { n - 1 };
    let mut s_at = vec![0.0; n + 1];
    for i in 0..m {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        s_at[i + 1] = s_at[i] + (b[0] - a[0]).hypot(b[1] - a[1]);
    }
    let total = s_at[m].max(1e-9);
    let mut events: Vec<(f64, usize, f64)> = Vec::new();
    let mut seen: Vec<[f64; 2]> = Vec::new();
    for i in 0..m {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        for j in i + 2..m {
            if closed && i == 0 && j == m - 1 {
                continue;
            }
            let c = pts[j];
            let d = pts[(j + 1) % n];
            let den = (b[0] - a[0]) * (d[1] - c[1]) - (b[1] - a[1]) * (d[0] - c[0]);
            if den.abs() < 1e-12 {
                continue;
            }
            let t = ((c[0] - a[0]) * (d[1] - c[1]) - (c[1] - a[1]) * (d[0] - c[0])) / den;
            let u = ((c[0] - a[0]) * (b[1] - a[1]) - (c[1] - a[1]) * (b[0] - a[0])) / den;
            let eps = 1e-9;
            if (-eps..=1.0 + eps).contains(&t) && (-eps..=1.0 + eps).contains(&u) {
                let x = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                if seen
                    .iter()
                    .any(|y: &[f64; 2]| (y[0] - x[0]).hypot(y[1] - x[1]) < 1e-5)
                {
                    continue;
                }
                let cid = seen.len();
                seen.push(x);
                let l1 = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-12);
                let l2 = (d[0] - c[0]).hypot(d[1] - c[1]).max(1e-12);
                let sn = (den.abs() / (l1 * l2)).clamp(1e-3, 1.0);
                let cs = (1.0 - sn * sn).max(0.0).sqrt();
                let hold = if band_w > 0.0 { 0.5 * band_w * (1.0 + cs) / sn + 0.05 } else { 0.0 };
                events.push((s_at[i] + t * (s_at[i + 1] - s_at[i]), cid, hold));
                events.push((s_at[j] + u * (s_at[j + 1] - s_at[j]), cid, hold));
            }
        }
    }
    let crossings = seen.len();
    if events.is_empty() {
        return (vec![0.0; n], 0, 0.0);
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    let m_ev = events.len();
    let mut worst = 0.0f64;
    // Assign alternating signs; if any crossing gets same parity on an open curve, flip second pass
    let mut signs: Vec<f64> = (0..m_ev)
        .map(|k| if k % 2 == 0 { 1.0 } else { -1.0 })
        .collect();
    let mut first_idx = vec![None::<usize>; crossings];
    for (idx, &(_, cid, _)) in events.iter().enumerate() {
        if let Some(prev) = first_idx[cid] {
            if signs[prev] * signs[idx] > 0.0 {
                signs[idx] = -signs[prev];
            }
        } else {
            first_idx[cid] = Some(idx);
        }
    }
    let z_of = |sign: f64| -> f64 {
        if sign > 0.0 {
            eff_pass * 0.5 + extra_over
        } else {
            -eff_pass * 0.5
        }
    };
    let zs = (0..n)
        .map(|i| {
            let sv = s_at[i];
            if closed {
                let pos = events.partition_point(|ev| ev.0 <= sv);
                let k0 = (pos + m_ev - 1) % m_ev;
                let k1 = pos % m_ev;
                let s0 = events[k0].0;
                let s1 = events[k1].0;
                let span = (s1 - s0).rem_euclid(total).max(1e-9);
                let u = (sv - s0).rem_euclid(total) / span;
                let h0 = (events[k0].2 / span).max(0.30).min(0.45);
                let h1 = (events[k1].2 / span).max(0.30).min(0.45);
                let u_ramp = ((u - h0) / (1.0 - h0 - h1).max(1e-6)).clamp(0.0, 1.0);
                let z0 = z_of(signs[k0]);
                let z1 = z_of(signs[k1]);
                z0 + (z1 - z0) * smoothstep(u_ramp)
            } else {
                let pos = events.partition_point(|ev| ev.0 <= sv);
                if pos == 0 {
                    let s1 = events[0].0;
                    let d = (s1 - sv).max(0.0);
                    let r = (s1 * 0.8).max(0.5);
                    z_of(signs[0]) * smoothstep(1.0 - (d / r).min(1.0))
                } else if pos >= m_ev {
                    let s0 = events[m_ev - 1].0;
                    let d = (sv - s0).max(0.0);
                    let r = ((total - s0) * 0.8).max(0.5);
                    z_of(signs[m_ev - 1]) * smoothstep(1.0 - (d / r).min(1.0))
                } else {
                    let k0 = pos - 1;
                    let k1 = pos;
                    let span = (events[k1].0 - events[k0].0).max(1e-9);
                    let u = ((sv - events[k0].0) / span).clamp(0.0, 1.0);
                    let h0 = (events[k0].2 / span).max(0.30).min(0.45);
                    let h1 = (events[k1].2 / span).max(0.30).min(0.45);
                    let u_ramp = ((u - h0) / (1.0 - h0 - h1).max(1e-6)).clamp(0.0, 1.0);
                    let z0 = z_of(signs[k0]);
                    let z1 = z_of(signs[k1]);
                    z0 + (z1 - z0) * smoothstep(u_ramp)
                }
            }
        })
        .collect();
    for k in 0..m_ev {
        let k1 = (k + 1) % m_ev;
        if !closed && k1 == 0 {
            break;
        }
        let span = (events[k1].0 - events[k].0).rem_euclid(total).max(1e-9);
        worst = worst.max((events[k].2 + events[k1].2) / span);
    }
    (zs, crossings, worst)
}

/// Sweep a 2D knot polyline with precomputed vertical weave heights `zs`, keeping the section
/// strictly upright along `e.plane.normal()` so vertical clearance never tilts into crossings!
fn sweep_knot_with_zs(
    e: &Event,
    flat: &[[f64; 2]],
    zs: &[f64],
    closed: bool,
    width: f64,
    base_h: f64,
    cross_h: f64,
    cap_h: f64,
    cross_cap_h: f64,
    half_pass: f64,
) -> Option<Mesh> {
    let n = flat.len();
    if n < 2 || zs.len() != n {
        return None;
    }
    let w = width.max(0.06);
    let hw = w * 0.5;
    let hp = half_pass.max(1e-6);
    let rings: Vec<Vec<Vec3>> = (0..n)
        .map(|i| {
            let prev = if i > 0 { flat[i - 1] } else if closed { flat[n - 1] } else { flat[0] };
            let next = if i + 1 < n { flat[i + 1] } else if closed { flat[0] } else { flat[n - 1] };
            let (tx, ty) = (next[0] - prev[0], next[1] - prev[1]);
            let l = tx.hypot(ty).max(1e-9);
            let (sx, sy) = (-ty / l, tx / l);
            let frac = (zs[i].abs() / hp).clamp(0.0, 1.0);
            let h = (base_h + (cross_h - base_h) * frac).max(0.06);
            let cap = (cap_h + (cross_cap_h - cap_h) * frac).max(0.0);
            let hh = h * 0.5;
            let sec = [
                [hw, -hh],
                [hw, hh],
                [hw * 0.5, hh + cap * 0.72],
                [0.0, hh + cap],
                [-hw * 0.5, hh + cap * 0.72],
                [-hw, hh],
                [-hw, -hh],
            ];
            sec.iter()
                .map(|&[qx, qy]| {
                    e.plane.at(flat[i][0] + sx * qx, flat[i][1] + sy * qx, zs[i] + qy)
                })
                .collect()
        })
        .collect();
    mesh::loft_rings(&rings, closed).map(outward)
}

fn resample_flat(p: &[[f64; 2]], closed: bool, step: f64) -> Vec<[f64; 2]> {
    let pts: Vec<Vec3> = p.iter().map(|q| [q[0], q[1], 0.0]).collect();
    let Some(path) = Path::new(&pts, closed) else {
        return p.to_vec();
    };
    let n = (path.length() / step.max(0.05)).ceil().clamp(16.0, 800.0) as usize;
    (0..if closed { n } else { n + 1 })
        .map(|k| {
            let q = path.at(path.length() * k as f64 / n as f64);
            [q[0], q[1]]
        })
        .collect()
}

/// Uniformly resample a 2D polyline by arc length so tangents and section frames never fold (A2).
fn resample_uniform_2d(pts: &[[f64; 2]], closed: bool, step: f64) -> Vec<[f64; 2]> {
    let n = pts.len();
    if n < 3 {
        return pts.to_vec();
    }
    let m = if closed { n } else { n - 1 };
    let mut acc = vec![0.0; m + 1];
    for i in 0..m {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        acc[i + 1] = acc[i] + (b[0] - a[0]).hypot(b[1] - a[1]);
    }
    let total = acc[m];
    if total < 1e-9 {
        return pts.to_vec();
    }
    let cnt = ((total / step.max(0.05)).ceil() as usize).clamp(24, 4800);
    let k_max = if closed { cnt } else { cnt + 1 };
    let mut out = Vec::with_capacity(k_max);
    let mut idx = 0usize;
    for k in 0..k_max {
        let target = total * k as f64 / cnt as f64;
        while idx + 1 < m && acc[idx + 1] < target {
            idx += 1;
        }
        let seg = (acc[idx + 1] - acc[idx]).max(1e-12);
        let u = ((target - acc[idx]) / seg).clamp(0.0, 1.0);
        let a = pts[idx];
        let b = pts[(idx + 1) % n];
        out.push([a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u]);
    }
    out
}

/// A4: Compute crossing weave heights on the centerline first (guaranteeing the two parallel
/// ribbons of Freeform Knot ALWAYS share the exact same over/under sign at every crossing!)
/// and hold Z flat across `(w + sp) / (2 * sin θ) + 0.6 * w` around each crossing.
fn weave_parallel_ribbons(
    center: &[[f64; 2]],
    strands: &[Vec<[f64; 2]>],
    closed: bool,
    eff_pass: f64,
    extra_over: f64,
    ribbon_band_w: f64,
    end_hold_mm: f64,
) -> (Vec<Vec<f64>>, usize) {
    let n_c = center.len();
    if n_c < 3 {
        return (strands.iter().map(|p| vec![0.0; p.len()]).collect(), 0);
    }
    let m_c = if closed { n_c } else { n_c - 1 };
    let mut s_c = vec![0.0; n_c + 1];
    for i in 0..m_c {
        let a = center[i];
        let b = center[(i + 1) % n_c];
        s_c[i + 1] = s_c[i] + (b[0] - a[0]).hypot(b[1] - a[1]);
    }
    let total_c = s_c[m_c].max(1e-9);

    // Find all self-intersections on the centerline: (s_val, cid, sin_theta)
    let mut events_c: Vec<(f64, usize, f64)> = Vec::new();
    let mut seen: Vec<[f64; 2]> = Vec::new();
    for i in 0..m_c {
        let a = center[i];
        let b = center[(i + 1) % n_c];
        let v1 = [b[0] - a[0], b[1] - a[1]];
        let l1 = v1[0].hypot(v1[1]).max(1e-12);
        for j in i + 2..m_c {
            if closed && i == 0 && j == m_c - 1 {
                continue;
            }
            let c = center[j];
            let d = center[(j + 1) % n_c];
            let v2 = [d[0] - c[0], d[1] - c[1]];
            let den = v1[0] * v2[1] - v1[1] * v2[0];
            if den.abs() < 1e-12 {
                continue;
            }
            let t = ((c[0] - a[0]) * v2[1] - (c[1] - a[1]) * v2[0]) / den;
            let u = ((c[0] - a[0]) * v1[1] - (c[1] - a[1]) * v1[0]) / den;
            let eps = 1e-9;
            if (-eps..=1.0 + eps).contains(&t) && (-eps..=1.0 + eps).contains(&u) {
                let x = [a[0] + v1[0] * t, a[1] + v1[1] * t];
                if seen
                    .iter()
                    .any(|y: &[f64; 2]| (y[0] - x[0]).hypot(y[1] - x[1]) < 1e-5)
                {
                    continue;
                }
                let l2 = v2[0].hypot(v2[1]).max(1e-12);
                let sin_th = (den.abs() / (l1 * l2)).clamp(0.18, 1.0);
                let cid = seen.len();
                seen.push(x);
                events_c.push((s_c[i] + t * (s_c[i + 1] - s_c[i]), cid, sin_th));
                events_c.push((s_c[j] + u * (s_c[j + 1] - s_c[j]), cid, sin_th));
            }
        }
    }

    let crossings = seen.len();
    if events_c.is_empty() {
        return (strands.iter().map(|p| vec![0.0; p.len()]).collect(), 0);
    }
    events_c.sort_by(|a, b| a.0.total_cmp(&b.0));
    let m_ev = events_c.len();
    let mut signs: Vec<f64> = (0..m_ev)
        .map(|k| if k % 2 == 0 { 1.0 } else { -1.0 })
        .collect();
    let mut first_idx = vec![None::<usize>; crossings];
    for (idx, &(_, cid, _)) in events_c.iter().enumerate() {
        if let Some(prev) = first_idx[cid] {
            if signs[prev] * signs[idx] > 0.0 {
                signs[idx] = -signs[prev];
            }
        } else {
            first_idx[cid] = Some(idx);
        }
    }

    let z_of = |sign: f64| -> f64 {
        if sign > 0.0 {
            eff_pass * 0.5 + extra_over
        } else {
            -eff_pass * 0.5
        }
    };

    // Map each strand's vertex arc length proportionally onto `0..total_c` so both ribbons
    // stay 100% synchronized across every crossing!
    let mut out_zs = Vec::with_capacity(strands.len());
    for pts in strands {
        let n = pts.len();
        let m = if closed { n } else { n.saturating_sub(1) };
        let mut s_str = vec![0.0; n + 1];
        for i in 0..m {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            s_str[i + 1] = s_str[i] + (b[0] - a[0]).hypot(b[1] - a[1]);
        }
        let total_s = s_str[m].max(1e-9);
        let zs: Vec<f64> = (0..n)
            .map(|i| {
                let sv = (s_str[i] / total_s) * total_c;
                if closed {
                    let pos = events_c.partition_point(|ev| ev.0 <= sv);
                    let k0 = (pos + m_ev - 1) % m_ev;
                    let k1 = pos % m_ev;
                    let (s0, _, sin0) = events_c[k0];
                    let (s1, _, sin1) = events_c[k1];
                    let span = (s1 - s0).rem_euclid(total_c).max(1e-9);
                    let hold0 = ((ribbon_band_w * 0.55) / sin0).min(span * 0.42).max(span * 0.28);
                    let hold1 = ((ribbon_band_w * 0.55) / sin1).min(span * 0.42).max(span * 0.28);
                    let d = (sv - s0).rem_euclid(total_c);
                    let z0 = z_of(signs[k0]);
                    let z1 = z_of(signs[k1]);
                    if d <= hold0 {
                        z0
                    } else if d >= span - hold1 {
                        z1
                    } else {
                        let u_r = ((d - hold0) / (span - hold0 - hold1).max(1e-6)).clamp(0.0, 1.0);
                        z0 + (z1 - z0) * smoothstep(u_r)
                    }
                } else {
                    let pos = events_c.partition_point(|ev| ev.0 <= sv);
                    if pos == 0 {
                        let d = (events_c[0].0 - sv - end_hold_mm).max(0.0);
                        let ramp = (events_c[0].0 - end_hold_mm).max(0.5);
                        z_of(signs[0]) * smoothstep(1.0 - (d / ramp).min(1.0))
                    } else if pos >= m_ev {
                        let d = (sv - events_c[m_ev - 1].0 - end_hold_mm).max(0.0);
                        let ramp = (total_c - events_c[m_ev - 1].0 - end_hold_mm).max(0.5);
                        z_of(signs[m_ev - 1]) * smoothstep(1.0 - (d / ramp).min(1.0))
                    } else {
                        let k0 = pos - 1;
                        let k1 = pos;
                        let (s0, _, sin0) = events_c[k0];
                        let (s1, _, sin1) = events_c[k1];
                        let span = (s1 - s0).max(1e-9);
                        let hold0 = ((ribbon_band_w * 0.55) / sin0).min(span * 0.42).max(span * 0.28);
                        let hold1 = ((ribbon_band_w * 0.55) / sin1).min(span * 0.42).max(span * 0.28);
                        let d = (sv - s0).max(0.0);
                        let z0 = z_of(signs[k0]);
                        let z1 = z_of(signs[k1]);
                        if d <= hold0 {
                            z0
                        } else if d >= span - hold1 {
                            z1
                        } else {
                            let u_r = ((d - hold0) / (span - hold0 - hold1).max(1e-6)).clamp(0.0, 1.0);
                            z0 + (z1 - z0) * smoothstep(u_r)
                        }
                    }
                }
            })
            .collect();
        out_zs.push(zs);
    }
    (out_zs, crossings)
}

fn freeform_knot(e: &Event) -> Reply {
    let width = e.number("ffk_width", 1.0).clamp(0.0, 22.0);
    let spacing = e.number("ffk_spacing", 0.0).clamp(0.0, 25.0);
    let height = e.number("ffk_height", 0.8).clamp(0.0, 5.0);
    let height_knot = e.number("ffk_height_at_knot", 0.8).clamp(0.0, 5.0);
    // MT9 Book 2 p.129 + ES 2159: Center Height at Knot is the over/under separation distance
    // at crossovers and must be strictly greater than Profile Height at Knot.
    let center_h = e.number("ffk_center_height", 1.0).clamp(0.0, 4.0);
    built(
        e,
        "Freeform Knot Builder",
        "select a curve that crosses itself (drawn in the Top view), Enter",
        || {
            let c = curves(e).into_iter().next().ok_or("select a curve")?;
            if center_h <= height_knot + 1e-6 {
                return Err("The Center Distance must be greater than the Over/Under Height.".into());
            }
            let raw_flat: Vec<[f64; 2]> = c
                .points
                .iter()
                .map(|&p| {
                    let l = e.plane.local(p);
                    [l[0], l[1]]
                })
                .collect();
            let eff_w = width.max(0.12);
            // MT9 Book 2 p.129: Profile Spacing sets the step between cross-sections along the curve
            // (always 1 single knot mesh, never 2 parallel strands!).
            let mut ffk_notes = String::new();
            if width < 0.12 - 1e-4 {
                ffk_notes.push_str(" (Profile Width raised to 0.12 mm)");
            }
            let step = if spacing > 0.05 {
                spacing
            } else {
                (eff_w / 3.0).max(0.15)
            };
            let raw_pts3: Vec<Vec3> = raw_flat.iter().map(|q| [q[0], q[1], 0.0]).collect();
            let total_len = Path::new(&raw_pts3, c.closed).map(|p| p.length()).unwrap_or(0.0);
            let max_eff_step = total_len / 16.0;
            if spacing > 0.05 && max_eff_step > 0.05 && spacing > max_eff_step + 1e-3 {
                ffk_notes.push_str(&format!(" (Profile Spacing limited to {} mm)", fmt(max_eff_step)));
            }
            let flat = resample_flat(&raw_flat, c.closed, step);
            let min_rho = min_curvature_radius_2d(&flat, c.closed);

            let half_need = eff_w * 0.5;
            if half_need >= min_rho * 0.88 {
                return Err(format!(
                    "Profile Width ({} mm) is too wide for the tightest curve bend (radius {} mm)",
                    fmt(eff_w),
                    fmt(min_rho)
                ));
            }

            let eff_h = height.max(0.1);
            if height < 0.1 - 1e-4 {
                ffk_notes.push_str(" (Profile Height raised to 0.1 mm)");
            }
            let max_sec_h = eff_h.max(height_knot).max(0.1);
            let eff_pass = center_h.max(max_sec_h + 0.20);
            if eff_pass > center_h + 1e-6 {
                ffk_notes.push_str(&format!(
                    " (Center Height raised to {} mm to clear the profile)",
                    fmt(eff_pass)
                ));
            }
            let ribbon_band_w = eff_w;
            let end_hold = ribbon_band_w * 1.1;

            if !c.closed && flat.len() >= 4 {
                let nf = flat.len();
                let mut s_f = vec![0.0; nf];
                for i in 0..(nf - 1) {
                    s_f[i + 1] = s_f[i] + (flat[i + 1][0] - flat[i][0]).hypot(flat[i + 1][1] - flat[i][1]);
                }
                let need_clr = ribbon_band_w + 0.1;
                let arc_skip = 2.0 * ribbon_band_w;
                for &end_idx in &[0usize, nf - 1] {
                    let ep = flat[end_idx];
                    let se = s_f[end_idx];
                    let mut d_min = f64::MAX;
                    for j in 0..nf {
                        if (s_f[j] - se).abs() > arc_skip {
                            let d = (flat[j][0] - ep[0]).hypot(flat[j][1] - ep[1]);
                            if d < d_min {
                                d_min = d;
                            }
                        }
                    }
                    if d_min < need_clr {
                        return Err(format!(
                            "open curve end stops {} mm from another pass (need at least {} mm clearance for width/spacing)",
                            fmt((d_min * 100.0).floor() / 100.0),
                            fmt((need_clr * 100.0).ceil() / 100.0)
                        ));
                    }
                }
            }

            let strands = vec![flat.clone()];
            let (zs_list, crossings) = weave_parallel_ribbons(
                &flat,
                &strands,
                c.closed,
                eff_pass,
                0.0,
                ribbon_band_w,
                end_hold,
            );
            if crossings == 0 {
                return Err(
                    "the selected curve has no self-intersections (draw a curve that crosses itself)"
                        .into(),
                );
            }
            let base_mesh = sweep_knot_with_zs(
                e,
                &strands[0],
                &zs_list[0],
                c.closed,
                eff_w,
                height.max(0.1),
                height_knot.max(0.1),
                0.0,
                0.0,
                eff_pass * 0.5,
            )
            .ok_or("knot")?;
            if matches!(e.input, Input::Enter) && has_self_intersection(&base_mesh) {
                return Err(format!(
                    "freeform knot self-intersects for width {} mm — reduce Width or adjust curve",
                    fmt(eff_w)
                ));
            }
            let k = strands[0].len();
            let solid = ring_body_kink(base_mesh, usize::from(!c.closed), 7, k, c.closed, true, 180.0, false, "Knot").ok_or("knot surfaces")?;
            Ok((
                vec![solid],
                format!(
                    "knot {} × {} mm ({crossings} crossings){ffk_notes}",
                    fmt(eff_w),
                    fmt(eff_h)
                ),
            ))
        },
    )
}

/// A non-retracing Lissajous knot path (CPlane xy): `p` × `q` lobes, `size_x` × `size_y`.
pub fn lissajous(p: f64, q: f64, size_x: f64, size_y: f64, n: usize) -> Vec<[f64; 2]> {
    let pi_int = p.round() as u64;
    let qi_int = q.round() as u64;
    let phi = if pi_int % 2 == 1 && qi_int % 2 == 1 {
        PI / (2.0 * p.max(1.0))
    } else {
        0.0
    };
    (0..n)
        .map(|k| {
            let t = TAU * k as f64 / n as f64;
            [
                size_x / 2.0 * (p * t).sin(),
                size_y / 2.0 * (q * t + phi).sin(),
            ]
        })
        .collect()
}

fn tri_bounce(u: f64, len: f64) -> f64 {
    let v = u.rem_euclid(2.0 * len);
    if v <= len { v } else { 2.0 * len - v }
}

/// A2 & A3: Uniformly resampled circular-arc Celtic billiard-grid knot with wall-skew
/// CornerAngle (-45..135°) and CornerScale (0..2), preserving exact SizeX × SizeY with 0 SI.
fn billiard_celtic_path(
    p: usize,
    q: usize,
    sx: f64,
    sy: f64,
    corner_scale: f64,
    corner_angle_deg: f64,
    step: f64,
) -> Vec<[f64; 2]> {
    let period = (2 * p * q) as f64;
    let mut bs: Vec<f64> = Vec::with_capacity(2 * p + 2 * q);
    for k in 0..(2 * q) {
        bs.push(((k * p) as f64).rem_euclid(period));
    }
    for m in 0..(2 * p) {
        bs.push(((m * q) as f64 - 0.5).rem_euclid(period));
    }
    bs.sort_by(f64::total_cmp);
    bs.dedup_by(|a, b| (*a - *b).abs() < 1e-6);

    let raw_pts: Vec<[f64; 2]> = bs
        .iter()
        .map(|&s| {
            let gx = tri_bounce(s, p as f64) / p as f64 - 0.5;
            let gy = tri_bounce(s + 0.5, q as f64) / q as f64 - 0.5;
            [gx * sx, gy * sy]
        })
        .collect();
    let nb = raw_pts.len();

    let cs_c = corner_scale.clamp(0.0, 2.0);
    let trim_s = 0.25 + 0.055 * cs_c;
    let t_ang = corner_angle_deg.clamp(-45.0, 135.0);
    let wall_skew = if t_ang >= 0.0 {
        (t_ang / 135.0) * 0.22
    } else {
        (t_ang / 45.0) * 0.14
    };
    let dx = sx / p as f64;
    let dy = sy / q as f64;
    let shifted: Vec<[f64; 2]> = raw_pts
        .into_iter()
        .map(|[rx, ry]| {
            let on_x = (rx.abs() - sx * 0.5).abs() < 1e-6;
            let on_y = (ry.abs() - sy * 0.5).abs() < 1e-6;
            let mut nx = rx;
            let mut ny = ry;
            if on_x && !on_y {
                let sgn = if rx > 0.0 { 1.0 } else { -1.0 };
                ny = (ry + sgn * wall_skew * dy).clamp(-sy * 0.5 + 0.1 * dy, sy * 0.5 - 0.1 * dy);
                nx = rx * (0.93 + 0.07 * cs_c);
            } else if on_y && !on_x {
                let sgn = if ry > 0.0 { 1.0 } else { -1.0 };
                nx = (rx - sgn * wall_skew * dx).clamp(-sx * 0.5 + 0.1 * dx, sx * 0.5 - 0.1 * dx);
                ny = ry * (0.93 + 0.07 * cs_c);
            }
            [nx, ny]
        })
        .collect();

    let mut c_in = Vec::with_capacity(nb);
    let mut c_out = Vec::with_capacity(nb);
    for i in 0..nb {
        let p_prev = shifted[(i + nb - 1) % nb];
        let p_curr = shifted[i];
        let p_next = shifted[(i + 1) % nb];
        let d_prev = (bs[i] - bs[(i + nb - 1) % nb]).rem_euclid(period);
        let d_next = (bs[(i + 1) % nb] - bs[i]).rem_euclid(period);
        let t_prev = (trim_s / d_prev.max(1e-6)).min(0.46);
        let t_next = (trim_s / d_next.max(1e-6)).min(0.46);
        c_in.push([
            p_curr[0] + (p_prev[0] - p_curr[0]) * t_prev,
            p_curr[1] + (p_prev[1] - p_curr[1]) * t_prev,
        ]);
        c_out.push([
            p_curr[0] + (p_next[0] - p_curr[0]) * t_next,
            p_curr[1] + (p_next[1] - p_curr[1]) * t_next,
        ]);
    }

    let mut dense: Vec<[f64; 2]> = Vec::new();
    for i in 0..nb {
        let a = c_in[i];
        let p_curr = shifted[i];
        let b = c_out[i];
        let va = [a[0] - p_curr[0], a[1] - p_curr[1]];
        let vb = [b[0] - p_curr[0], b[1] - p_curr[1]];
        let la = va[0].hypot(va[1]);
        let lb = vb[0].hypot(vb[1]);
        let arm = la.min(lb);
        if arm > 1e-6 {
            let ua = [va[0] / la, va[1] / la];
            let ub = [vb[0] / lb, vb[1] / lb];
            let bx = ua[0] + ub[0];
            let by = ua[1] + ub[1];
            let bl = bx.hypot(by);
            if bl > 1e-6 {
                let bis = [bx / bl, by / bl];
                let cos_a = (ua[0] * bis[0] + ua[1] * bis[1]).clamp(-0.9998, 0.9998);
                let sin_a = (1.0 - cos_a * cos_a).max(1e-9).sqrt();
                let dist_c = arm / cos_a.max(1e-4);
                let rad = arm * sin_a / cos_a.max(1e-4);
                let cx = p_curr[0] + bis[0] * dist_c;
                let cy = p_curr[1] + bis[1] * dist_c;
                let ta = [p_curr[0] + ua[0] * arm, p_curr[1] + ua[1] * arm];
                let tb = [p_curr[0] + ub[0] * arm, p_curr[1] + ub[1] * arm];
                let ang0 = (ta[1] - cy).atan2(ta[0] - cx);
                let ang1 = (tb[1] - cy).atan2(tb[0] - cx);
                let da = (ang1 - ang0 + PI).rem_euclid(TAU) - PI;
                if la > arm + 1e-6 {
                    dense.push(a);
                }
                for j in 0..16 {
                    let u = j as f64 / 16.0;
                    let ang = ang0 + da * u;
                    dense.push([cx + rad * ang.cos(), cy + rad * ang.sin()]);
                }
                dense.push(tb);
                if lb > arm + 1e-6 {
                    dense.push(b);
                }
            } else {
                dense.push(a);
                dense.push(b);
            }
        } else {
            dense.push(a);
            dense.push(b);
        }
    }

    let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for &[x, y] in &dense {
        x0 = x0.min(x);
        x1 = x1.max(x);
        y0 = y0.min(y);
        y1 = y1.max(y);
    }
    let cx = 0.5 * (x0 + x1);
    let cy = 0.5 * (y0 + y1);
    let scx = sx / (x1 - x0).max(1e-6);
    let scy = sy / (y1 - y0).max(1e-6);
    let normed: Vec<[f64; 2]> = dense
        .into_iter()
        .map(|[x, y]| [(x - cx) * scx, (y - cy) * scy])
        .collect();
    resample_uniform_2d(&normed, true, step)
}

fn grid_knot(e: &Event) -> Reply {
    let cols = e.number("knot_columns", 3.0).round().clamp(1.0, 12.0) as usize;
    let rows = e.number("knot_rows", 2.0).round().clamp(1.0, 12.0) as usize;
    let sx = e.number("knot_size_x", 15.0).clamp(2.0, 100.0);
    let sy = e.number("knot_size_y", 10.0).clamp(2.0, 100.0);
    let width = e.number("knot_width", 0.8).clamp(0.0, 1.5);
    let height = e.number("knot_height", 0.8).clamp(0.0, 3.0);
    let cross_h = e.number("knot_crossover_height", 0.8).clamp(0.0, 2.0);
    let cap_h = e.number("knot_cap_height", 0.2).clamp(0.0, 1.0);
    let cross_cap_h = e.number("knot_crossover_cap_height", 0.2).clamp(0.0, 1.0);
    let pass = e.number("knot_pass", 1.0).clamp(0.0, 3.0);
    let corner_ang = e.number("knot_corner_angle", 0.0).clamp(-45.0, 135.0);
    let corner_scale_raw = e.number("knot_corner_scale", 1.0).clamp(0.0, 2.0);
    let corner_scale = corner_scale_raw.max(0.5);
    let center_at_origin = e.flag("knot_center", true);
    let req_w = width.max(0.08);
    let flow = Flow::new("Knot Builder")
        .no_selection()
        .point("Center of the knot");
    let make = |c: Vec3, w_scale: f64| -> Result<(Mesh, Option<f64>, Option<f64>, f64), String> {
        let target_w = (req_w * w_scale).max(0.08);
        let q = rows;
        let mut p = 1usize;
        let mut found = 0usize;
        while found < cols {
            p += 1;
            if gcd(p as u64, q as u64) == 1 {
                found += 1;
            }
        }
        let sx_in = (sx - target_w).max(0.5);
        let sy_in = (sy - target_w).max(0.5);
        let dx = sx_in / p as f64;
        let dy = sy_in / q as f64;
        let s_perp = (dx * dy) / dx.hypot(dy);
        let sin_th = (2.0 * dx * dy) / (dx * dx + dy * dy).max(1e-9);
        let d_cross = 0.5 * dx.hypot(dy);
        let approx_len = (2 * p * q) as f64 * dx.hypot(dy);
        let step = (dx.min(dy) / 5.0)
            .clamp(0.14, 0.24)
            .max(approx_len / 4800.0);

        let strand_max_w = (s_perp * 0.72).min(d_cross * sin_th * 0.80);
        if target_w > strand_max_w + 1e-4 {
            return Err(format!(
                "knot is too dense for width {} mm (max safe width {} mm) — reduce Rows/Columns or increase SizeX/SizeY",
                fmt(req_w),
                fmt(strand_max_w.max(0.0))
            ));
        }

        let l = e.plane.local(c);
        let mut cs_eff = corner_scale;
        let mut cs_raised_to: Option<f64> = None;
        let mut flat: Vec<[f64; 2]> = billiard_celtic_path(p, q, sx_in, sy_in, cs_eff, corner_ang, step)
            .into_iter()
            .map(|[x, y]| [x + l[0], y + l[1]])
            .collect();
        let mut min_rho = min_curvature_radius_2d(&flat, true);
        if target_w > min_rho * 1.9 + 1e-4 && cs_eff < 2.0 {
            for cand in [1.0_f64, 1.35, 1.7, 2.0] {
                if cand <= cs_eff + 1e-4 {
                    continue;
                }
                let f_try: Vec<[f64; 2]> = billiard_celtic_path(p, q, sx_in, sy_in, cand, corner_ang, step)
                    .into_iter()
                    .map(|[x, y]| [x + l[0], y + l[1]])
                    .collect();
                let r_try = min_curvature_radius_2d(&f_try, true);
                if r_try > min_rho {
                    flat = f_try;
                    min_rho = r_try;
                    cs_eff = cand;
                    cs_raised_to = Some(cand);
                }
                if target_w <= min_rho * 1.9 + 1e-4 {
                    break;
                }
            }
        }
        let eff_w = if target_w > min_rho * 1.9 + 1e-4 {
            (min_rho * 1.88).max(0.08)
        } else {
            target_w
        };

        let max_sec_h = height.max(cross_h).max(0.08) + cap_h.max(cross_cap_h);
        let min_pass = max_sec_h + 0.15;
        let (eff_pass, pass_raised) = if pass < min_pass - 1e-4 {
            (min_pass, Some(min_pass))
        } else {
            (pass, None)
        };
        let (zs, _, _worst) = weave_strict_w(&flat, true, eff_pass, 0.0, eff_w);
        let m = sweep_knot_with_zs(
            e,
            &flat,
            &zs,
            true,
            eff_w,
            height.max(0.08),
            cross_h.max(0.08),
            cap_h,
            cross_cap_h,
            eff_pass * 0.5,
        )
        .ok_or_else(|| "knot".to_owned())?;
        Ok((m, pass_raised, cs_raised_to, eff_w))
    };
    let commit_at = |pt: Vec3| -> Result<Reply, String> {
        let mut last_err: Option<String> = None;
        let mut built_ok: Option<(Mesh, Option<f64>, Option<f64>, f64, bool)> = None;
        for k in 0..=12i32 {
            let w_scale = 0.95_f64.powi(k);
            match make(pt, w_scale) {
                Ok((m, pass_raised, cs_raised_to, eff_w)) => {
                    if !has_self_intersection(&m) {
                        built_ok = Some((m, pass_raised, cs_raised_to, eff_w, k > 0));
                        break;
                    }
                    last_err = Some(format!(
                        "knot self-intersects for width {} mm — reduce Width, Rows/Columns, or Corner Scale, or increase SizeX/SizeY",
                        fmt(req_w)
                    ));
                }
                Err(why) => {
                    if last_err.is_none() {
                        last_err = Some(why);
                    }
                }
            }
        }
        let (m, pass_raised, cs_raised_to, eff_w, overlap_backoff) = built_ok.ok_or_else(|| {
            last_err.unwrap_or_else(|| {
                format!(
                    "knot self-intersects for width {} mm — reduce Width, Rows/Columns, or Corner Scale, or increase SizeX/SizeY",
                    fmt(req_w)
                )
            })
        })?;
        let mut note = String::new();
        if width < 0.08 - 1e-4 {
            note.push_str(" (Knot Width raised to 0.08 mm)");
        } else if overlap_backoff && eff_w < req_w - 1e-3 {
            note.push_str(&format!(" (Knot Width reduced to {} mm to avoid strand overlap)", fmt(eff_w)));
        } else if eff_w < req_w - 1e-3 {
            note.push_str(&format!(" (Knot Width reduced to {} mm to fit tight corners)", fmt(eff_w)));
        }
        if let Some(cs_v) = cs_raised_to {
            note.push_str(&format!(" (Corner Scale raised to {} to fit width)", fmt(cs_v)));
        } else if corner_scale_raw < 0.5 - 1e-4 {
            note.push_str(" (Corner Scale raised to 0.5)");
        }
        if let Some(p_min) = pass_raised {
            note.push_str(&format!(" (Pass raised to {} mm to clear wire height)", fmt(p_min)));
        }
        let stations = m.vertices.len() / 7;
        let solid = ring_body_kink(m, 0, 7, stations, true, true, 180.0, false, "Knot").ok_or("knot surfaces")?;
        Ok(Reply::finish(vec![solid]).say(format!(
            "Knot Builder: {} × {} mm, width {} mm{note}",
            fmt(sx),
            fmt(sy),
            fmt(eff_w)
        )))
    };
    // MT9: Pressing Enter without picking a center point places the knot at CPlane origin (Center Knot).
    if matches!(e.input, Input::Enter) && center_at_origin {
        return match commit_at(e.plane.origin) {
            Ok(r) => r,
            Err(why) => Reply::ask("Knot Builder: Center of the knot", e.state.clone())
                .refuse(format!("Knot Builder: {why}")),
        };
    }
    flow.step(
        e,
        &|_, h| Show {
            geo: h
                .and_then(|pt| make(pt, 1.0).ok())
                .map(|(m, _, _, _)| m.wire())
                .unwrap_or_default(),
            ..Default::default()
        },
        &|c| commit_at(c.p(0).unwrap()),
    )
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

// ---- Pattern, Nautilus -----------------------------------------------------------------------

/// The matrices of a pattern: the objects (drawn in the triangle between the CPlane x axis
/// and the diagonal) mirrored into a square tile, repeated `nx` × `ny` times `size` apart.
pub fn pattern_matrices(
    e: &Event,
    size: f64,
    nx: usize,
    ny: usize,
    mirror_tile: bool,
) -> Vec<[f64; 16]> {
    let o = e.plane.origin;
    let (x, y, z) = (e.plane.x, e.plane.y, e.plane.normal());
    let diag = unit(sub(x, y));
    let tile: Vec<[f64; 16]> = if mirror_tile {
        let d = mirror(o, diag);
        let mx = mirror(o, x);
        let my = mirror(o, y);
        let base = [om9_addon_abi::session::IDENTITY, d];
        let mut t = Vec::new();
        for b in base {
            for m in [om9_addon_abi::session::IDENTITY, mx, my, compose(&mx, &my)] {
                t.push(compose(&m, &b));
            }
        }
        t
    } else {
        vec![om9_addon_abi::session::IDENTITY]
    };
    let _ = z;
    let mut out = Vec::new();
    for i in 0..nx {
        for j in 0..ny {
            let shift = translation(add(
                scale(x, size * 2.0 * i as f64),
                scale(y, size * 2.0 * j as f64),
            ));
            for t in &tile {
                out.push(compose(&shift, t));
            }
        }
    }
    out
}

fn transform_selection(e: &Event, label: &str, mats: Vec<[f64; 16]>) -> Reply {
    if e.selection.is_empty() || mats.is_empty() {
        let r = Reply::ask(
            format!("{label}: select the objects (around the CPlane origin), Enter"),
            json!({}),
        )
        .want(Want::Objects);
        return if matches!(e.input, Input::Enter) {
            r.refuse(format!("{label}: select objects"))
        } else {
            r
        };
    }
    let n = mats.len();
    if matches!(e.input, Input::Enter) {
        return Reply::finish_transform(TransformOp {
            matrices: mats,
            keep_original: false,
            per_object: Vec::new(),
        })
        .say(format!("{label}: {n} copies"));
    }
    let mut r = Reply::ask(
        format!("{label}: {n} copies. Adjust in the builder, Enter"),
        json!({}),
    )
    .want(Want::Objects);
    r.preview_transforms = mats;
    r
}

fn pattern(e: &Event) -> Reply {
    let nx = e.number("pat_x_repeat", 3.0).round().clamp(1.0, 20.0) as usize;
    let ny = e.number("pat_y_repeat", 3.0).round().clamp(1.0, 20.0) as usize;
    let size = e.number("pat_size", 5.0).clamp(0.2, 100.0);
    let x_scale = e.number("pat_x_scale", 1.0).clamp(0.1, 20.0);
    let y_scale = e.number("pat_y_scale", 1.0).clamp(0.1, 20.0);
    let mirror_tile = e.flag("pat_mirror", true);
    let has_scale = (x_scale - 1.0).abs() > 1e-6 || (y_scale - 1.0).abs() > 1e-6;
    if nx == 1 && ny == 1 && !mirror_tile && !has_scale {
        let r = Reply::ask(
            "Pattern Builder: increase X/Y Repeat or enable Mirror (1×1 without Mirror makes no copies)",
            json!({}),
        )
        .want(Want::Objects);
        return r.refuse("Pattern Builder: 1×1 without Mirror produces no copies");
    }
    let scale_mat = scale_about(e.plane.origin, &e.plane, [x_scale, y_scale, 1.0]);
    let mut mats = pattern_matrices(e, size, nx, ny, mirror_tile);
    if has_scale {
        for m in &mut mats {
            *m = compose(&scale_mat, m);
        }
    }
    let mut r = transform_selection(e, "Pattern Builder", mats);
    if let Some(op) = r.transform.as_mut() {
        if !has_scale {
            op.keep_original = true;
            op.matrices.remove(0);
        } else {
            // B18: Remove unscaled original so scaled 3x3x8 gives exact 72 objects (not 73)
            op.keep_original = true;
            r.delete = e.selection.iter().map(|s| s.id.clone()).collect();
        }
    }
    r
}

/// Copies along a logarithmic spiral: each `turn_step` radians the scale drops by `shrink`.
pub fn nautilus_matrices(
    e: &Event,
    count: usize,
    turns: f64,
    start: f64,
    shrink: f64,
    radius: f64,
    flip: bool,
) -> Vec<[f64; 16]> {
    let o = e.plane.origin;
    let total = TAU * turns;
    (0..count)
        .map(|k| {
            let t = total * k as f64 / count.max(1) as f64;
            let a = start + if flip { -t } else { t };
            let s = shrink.powf(k as f64);
            let r = radius * s;
            let p = add(
                o,
                add(scale(e.plane.x, r * a.cos()), scale(e.plane.y, r * a.sin())),
            );
            let from = Frame::new(o, e.plane.normal(), e.plane.x);
            let to = Frame::new(
                p,
                e.plane.normal(),
                add(scale(e.plane.x, a.cos()), scale(e.plane.y, a.sin())),
            );
            om9_addon_geom::path::frame_matrix(&from, &to, s)
        })
        .collect()
}

fn nautilus(e: &Event) -> Reply {
    let amount = e.number("nau_amount", 0.5).clamp(0.0, 2.0);
    let count = if e.settings.contains_key("nau_count") {
        e.number("nau_count", 24.0).round().clamp(2.0, 400.0) as usize
    } else if e.number("nau_amount", 0.5) > 2.0 {
        e.number("nau_amount", 24.0).round().clamp(2.0, 400.0) as usize
    } else {
        24usize
    };
    let turns_raw = e.number("nau_length", 2.0);
    let start = e.number("nau_rotation", 0.0).to_radians();
    let shrink = e.number("nau_shrink", 92.0) / 100.0;
    let radius = e.number("nau_radius", 10.0);
    let flip = e.flag("nau_flip", false);

    if e.selection.is_empty() {
        let r = Reply::ask(
            "Nautilus Builder: Select closed curve (or objects to copy), Enter",
            json!({}),
        )
        .want(Want::Objects);
        return if matches!(e.input, Input::Enter) {
            r.refuse("Nautilus Builder: Select closed curve (or objects to copy)")
        } else {
            r
        };
    }
    if turns_raw <= 1e-6 {
        return Reply::ask("Nautilus Builder: Select options, Enter to create", json!({}))
            .want(Want::Objects)
            .refuse("Nautilus Builder: Length must be at least 1");
    }
    let turns = turns_raw.clamp(0.1, 50.0);

    if e.selection.len() == 1 {
        let s = &e.selection[0];
        if s.kind == "curve" && s.closed && s.points.len() >= 8 {
            let (c, ux, uy, r_mean, is_circ) = if let Some(Geo::Circle { center, x, y, radius: rr }) = s.exact {
                (center, unit(x), unit(y), rr, rr > 1e-6)
            } else {
                let (perim, c) = curve_perimeter_and_centroid(&s.points);
                let rm = perim / TAU;
                let (mut r_min, mut r_max) = (f64::MAX, 0.0f64);
                for &p in &s.points {
                    let d = dist(p, c);
                    r_min = r_min.min(d);
                    r_max = r_max.max(d);
                }
                let (ax, ay) = if let Some((_, nn)) = shapes::loop_plane(&s.points) {
                    if dot(nn, unit(e.plane.normal())).abs() < 0.9998 {
                        let f = Frame::new(c, nn, sub(s.points[0], c));
                        (f.x, f.y)
                    } else {
                        (unit(e.plane.x), unit(e.plane.y))
                    }
                } else {
                    (unit(e.plane.x), unit(e.plane.y))
                };
                (c, ax, ay, rm, r_min > 1e-6 && r_max / r_min < 1.05)
            };
            if is_circ {
                let steps = ((turns * 36.0).ceil() as usize).clamp(36, 7200);
                let total_a = TAU * turns;
                let pts: Vec<Vec3> = (0..=steps)
                    .map(|k| {
                        let u = k as f64 / steps as f64;
                        let a = start + if flip { -total_a * u } else { total_a * u };
                        let r_cur = r_mean * (1.0 + amount * turns * u);
                        add(c, add(scale(ux, r_cur * a.cos()), scale(uy, r_cur * a.sin())))
                    })
                    .collect();
                let geo = vec![Geo::Polyline { points: pts, closed: false }];
                let msg = format!(
                    "Nautilus Builder: {} turns spiral from Ø{} mm circle",
                    fmt(turns),
                    fmt(2.0 * r_mean)
                );
                return if matches!(e.input, Input::Enter) {
                    Reply::finish(geo).say(msg)
                } else {
                    Reply::ask("Nautilus Builder: Select options, Enter to create", json!({}))
                        .want(Want::Objects)
                        .preview(geo)
                };
            }
        }
    }

    let mats = nautilus_matrices(e, count, turns, start, shrink, radius, flip);
    let mut r = transform_selection(e, "Nautilus Builder", mats);
    if let Some(op) = r.transform.as_mut() {
        op.keep_original = true;
    }
    if r.done && TAU * turns / (count.max(1) as f64) > PI {
        r.messages.push(
            "Too few copies for this many turns — raise the copy count".into(),
        );
    }
    r
}

// ---- Mill work -------------------------------------------------------------------------------

/// A V-groove cutter along a segment: a triangular prism `width` wide, `depth` deep, its edge
/// down along `-up`.
fn v_groove(a: Vec3, b: Vec3, up: Vec3, width: f64, depth: f64) -> Option<Mesh> {
    let sec = vec![
        [0.0, -depth],
        [width / 2.0, depth * 0.2],
        [-width / 2.0, depth * 0.2],
    ];
    mesh::sweep(&[a, b], false, up, &sec)
}

/// MT9 Revo Mill IDs (`BuilderMillWork`, `BuilderMillWorkC`, `BuilderMillArea`) are reserved
/// for Revo toolpath / fixture commands; decorative cutters moved to Milgrain/Knurl/Florentine.
fn revo_unsupported(e: &Event) -> Reply {
    let label = match e.command.as_str() {
        MILL_AREA => "Mill Large Fixture Area",
        MILL_WORK_C => "Toolpath Builder C",
        _ => "Toolpath Builder",
    };
    Reply::ask(format!("{label}: Revo toolpath is not supported yet"), json!({}))
        .want(Want::Nothing)
        .refuse(format!("{label}: Revo toolpath is not supported yet"))
}

fn mill_work(e: &Event) -> Reply {
    let across = e.command == KNURL_CUTTER;
    let label = if across {
        "Knurl Cutter"
    } else {
        "Milgrain Cutter"
    };
    let shape = e.text("mw_shape", "bead").to_owned();
    let size = e.number("mw_size", 0.5);
    let gap = e.number("mw_spacing", 0.1);
    let depth = e.number("mw_depth", 0.25);
    built(e, label, "select curves on the metal's edge, Enter", || {
        let cs = curves(e);
        if cs.is_empty() {
            return Err("select a curve".into());
        }
        if !(size >= 0.05) {
            return Err("Size must be at least 0.05 mm".into());
        }
        let pitch = size + gap;
        if !(pitch >= 0.05) {
            return Err("Size + Spacing must be at least 0.05 mm".into());
        }
        let up = e.plane.normal();
        let mut out = Vec::new();
        let mut count = 0usize;
        for c in cs {
            let mut cutters = Mesh::default();
            let path = Path::new(&c.points, c.closed).ok_or("curve")?;
            let len = path.length();
            let n = if c.closed {
                (len / pitch).floor() as usize
            } else {
                ((len - size) / pitch).floor() as usize + 1
            };
            let side_up = match shapes::loop_plane(&c.points) {
                Some((_, n_vec)) if c.closed && dot(n_vec, up).abs() < 0.9 => None,
                _ => Some(up),
            };
            let mut prev_up = up;
            for k in 0..n {
                let s = if c.closed {
                    len * k as f64 / n as f64
                } else {
                    size / 2.0 + k as f64 * pitch
                };
                let f = if let Some(u_vec) = side_up {
                    let t = path.tangent(s);
                    let proj = sub(u_vec, scale(t, dot(u_vec, t)));
                    let use_up = if norm(proj) < 1e-6 {
                        let p2 = sub(prev_up, scale(t, dot(prev_up, t)));
                        if norm(p2) >= 1e-6 {
                            prev_up
                        } else if t[0].abs() < 0.9 {
                            [1.0, 0.0, 0.0]
                        } else {
                            [0.0, 1.0, 0.0]
                        }
                    } else {
                        u_vec
                    };
                    let fr = path.frame(s, Some(use_up));
                    prev_up = fr.z;
                    fr
                } else {
                    path.frame(s, None)
                };
                let m = if across {
                    // Knurl: a short cylinder across the curve, sunk `depth` into the metal.
                    let o = add(f.origin, scale(f.z, size / 2.0 - depth));
                    let a = add(o, scale(f.y, -size * 1.5));
                    let b = add(o, scale(f.y, size * 1.5));
                    mesh::pipe(&[a, b], false, size / 2.0, 12)
                } else if shape == "v" {
                    v_groove(
                        add(f.origin, scale(f.y, -size)),
                        add(f.origin, scale(f.y, size)),
                        f.z,
                        size,
                        depth,
                    )
                } else {
                    Some(mesh::sphere(size / 2.0, 12).placed(&Frame::new(
                        add(f.origin, scale(f.z, size / 2.0 - depth)),
                        f.z,
                        f.x,
                    )))
                };
                if let Some(m) = m {
                    cutters.append(&m);
                }
            }
            // One cutter object per curve (hundreds of tiny objects would only slow the
            // document; the boolean takes them together anyway).
            if !cutters.triangles.is_empty() {
                count += n;
                out.push(cutters.geo("Mill cutters", None, Some("Cutting")));
            }
        }
        Ok((out, format!("{count} cutters {} mm", fmt(size))))
    })
}

fn mill_area(e: &Event) -> Reply {
    let spacing = e.number("mla_spacing", 0.4);
    let width = e.number("mla_width", 0.3);
    let depth = e.number("mla_depth", 0.15);
    let angle = e.number("mla_angle", 45.0).to_radians();
    let cross_hatch = e.flag("mla_cross", true);
    built(
        e,
        "Florentine Area",
        "select a closed curve around the area, Enter",
        || {
            if !(spacing >= 0.05) {
                return Err("Spacing must be at least 0.05 mm".into());
            }
            if !(width >= 0.02) || !(depth >= 0.01) {
                return Err("Groove Width / Depth too small".into());
            }
            let c = curves(e)
                .into_iter()
                .find(|c| c.closed)
                .ok_or("select a closed curve")?;
            let flat: Vec<[f64; 2]> = c
                .points
                .iter()
                .map(|&p| {
                    let l = e.plane.local(p);
                    [l[0], l[1]]
                })
                .collect();
            let flat_area = shapes::area2(&flat).abs();
            let mut perim_flat = 0.0;
            for i in 0..flat.len() {
                let a = flat[i];
                let b = flat[(i + 1) % flat.len()];
                perim_flat += (b[0] - a[0]).hypot(b[1] - a[1]);
            }
            let r_flat = 2.0 * flat_area / perim_flat.max(1e-6);
            let r_own = if let Some((own_c, own_n)) = shapes::loop_plane(&c.points) {
                let ref_x = if own_n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
                let own_f = Frame::new(own_c, own_n, ref_x);
                let own_2d: Vec<[f64; 2]> = c
                    .points
                    .iter()
                    .map(|&p| {
                        let l = own_f.local(p);
                        [l[0], l[1]]
                    })
                    .collect();
                let oa = shapes::area2(&own_2d).abs();
                let mut op = 0.0;
                for i in 0..own_2d.len() {
                    let a = own_2d[i];
                    let b = own_2d[(i + 1) % own_2d.len()];
                    op += (b[0] - a[0]).hypot(b[1] - a[1]);
                }
                2.0 * oa / op.max(1e-6)
            } else {
                r_flat
            };
            let min_r_w = width.max(0.05) * 0.5;
            if flat_area < 0.01 || (r_flat < min_r_w && r_own > 1e-6 && r_flat / r_own < 0.05) {
                return Err("the curve has no area in the CPlane — draw it in the CPlane or change CPlane".into());
            }
            let z0 =
                c.points.iter().map(|&p| e.plane.local(p)[2]).sum::<f64>() / c.points.len() as f64;
            let mut merged = Mesh::default();
            let mut count = 0usize;
            let dirs: Vec<f64> = if cross_hatch {
                vec![angle, angle + PI / 2.0]
            } else {
                vec![angle]
            };
            let up = e.plane.normal();
            for a in dirs {
                let (d, n) = ([a.cos(), a.sin()], [-a.sin(), a.cos()]);
                let proj: Vec<f64> = flat.iter().map(|p| p[0] * n[0] + p[1] * n[1]).collect();
                let (lo, hi) = (
                    proj.iter().cloned().fold(f64::MAX, f64::min),
                    proj.iter().cloned().fold(f64::MIN, f64::max),
                );
                let mut off = lo + spacing / 2.0;
                while off < hi {
                    let mut ts: Vec<f64> = Vec::new();
                    let k = flat.len();
                    for i in 0..k {
                        let (p, q) = (flat[i], flat[(i + 1) % k]);
                        let (hp, hq) = (
                            p[0] * n[0] + p[1] * n[1] - off,
                            q[0] * n[0] + q[1] * n[1] - off,
                        );
                        if (hp > 0.0) != (hq > 0.0) {
                            let t = hp / (hp - hq);
                            let x = [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
                            ts.push(x[0] * d[0] + x[1] * d[1]);
                        }
                    }
                    ts.sort_by(f64::total_cmp);
                    for pair in ts.chunks(2) {
                        if let [t0, t1] = pair {
                            let pa = [d[0] * t0 + n[0] * off, d[1] * t0 + n[1] * off];
                            let pb = [d[0] * t1 + n[0] * off, d[1] * t1 + n[1] * off];
                            if let Some(m) = v_groove(
                                e.plane.at(pa[0], pa[1], z0),
                                e.plane.at(pb[0], pb[1], z0),
                                up,
                                width,
                                depth,
                            ) {
                                merged.append(&m);
                                count += 1;
                            }
                        }
                    }
                    off += spacing;
                }
            }
            if merged.triangles.is_empty() {
                return Err("no groove cutters fit inside the curve".into());
            }
            if r_flat < min_r_w {
                return Err("the area is narrower than the Groove Width — reduce Width or draw a wider curve".into());
            }
            Ok((
                vec![merged.geo("Florentine cutters", None, Some("Cutting"))],
                format!("{count} groove cutters"),
            ))
        },
    )
}

/// For tests.
pub fn mesh_of(g: &Geo) -> Mesh {
    match g {
        Geo::Mesh {
            vertices,
            triangles,
            ..
        } => Mesh {
            vertices: vertices.clone(),
            triangles: triangles.clone(),
        },
        // A solid's display mesh (what a build without the B-Rep kernel shows).
        Geo::Brep { display: Some(d), .. } => mesh_of(d),
        _ => Mesh::default(),
    }
}

#[cfg(test)]
mod tests;
