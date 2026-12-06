// SPDX-License-Identifier: LGPL-2.1-or-later
//! Two builders in the MatrixGold style, beside the Matrix 9 Builder menu:
//! - **Mesh Pattern** (`BuilderMeshPattern`): an open lattice (honeycomb, diamond, square,
//!   circle, organic, filigree) on the CPlane, wrapped along a selected ring rail, or laid on a
//!   selected surface or mesh.
//! - **Bail Creator** (`BuilderBailCreator`): a pendant bail from a style library and a wire
//!   profile, placed on top of the selected pendant (or at the CPlane origin).
//!
//! Both are BUILDERS-panel commands like the rest of this crate: every value comes from the
//! panel (`e.settings`), the viewport shows the real result, Enter creates it.
use super::built;
use om9_addon_abi::session::{Event, Geo, Plane, Selected, Vec3, add, cross, dist, dot, fmt, norm, scale, sub, unit};
use om9_addon_geom::mesh::Mesh;
use om9_addon_geom::nurbs::Srf;
use om9_addon_geom::sdf::{self, Grid, closest_on_triangle};
use om9_addon_geom::shapes;
use std::f64::consts::{PI, TAU};

const EPS: f64 = 1e-9;

/// Bail values (mm) as the panel gives them.
#[derive(Clone)]
struct BailState {
    style: String,
    profile: String,
    height: f64,
    width: f64,
    top_width: f64,
    depth: f64,
    thickness: f64,
    pinch: f64,
}

fn is_curve_like(s: &Selected) -> bool {
    s.kind == "curve" && s.points.len() >= 2
}

fn is_surface_like(s: &Selected) -> bool {
    matches!(s.exact, Some(Geo::Surface { .. }))
        || (s.kind != "curve" && s.mesh.as_ref().is_some_and(|m| !m.triangles.is_empty()))
}

fn selection_bbox(selection: &[Selected], fallback: Vec3) -> [Vec3; 2] {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for o in selection {
        for i in 0..3 {
            lo[i] = lo[i].min(o.bbox[0][i]);
            hi[i] = hi[i].max(o.bbox[1][i]);
        }
    }
    if lo[0].is_finite() {
        [lo, hi]
    } else {
        [fallback, fallback]
    }
}

fn bbox_center(b: [Vec3; 2]) -> Vec3 {
    scale(add(b[0], b[1]), 0.5)
}

fn curve_arc_lengths(pts: &[Vec3]) -> Vec<f64> {
    let mut acc = Vec::with_capacity(pts.len());
    acc.push(0.0);
    let mut total = 0.0;
    for w in pts.windows(2) {
        total += dist(w[0], w[1]);
        acc.push(total);
    }
    acc
}

fn eval_polyline(pts: &[Vec3], lengths: &[f64], t: f64) -> (Vec3, Vec3) {
    if pts.is_empty() {
        return ([0.0; 3], [1.0, 0.0, 0.0]);
    }
    if pts.len() == 1 {
        return (pts[0], [1.0, 0.0, 0.0]);
    }
    let total = *lengths.last().unwrap_or(&0.0);
    if total < EPS {
        return (pts[0], [1.0, 0.0, 0.0]);
    }
    let target = t.clamp(0.0, 1.0) * total;
    let idx = lengths
        .partition_point(|&l| l < target)
        .saturating_sub(1)
        .min(pts.len() - 2);
    let seg_len = (lengths[idx + 1] - lengths[idx]).max(EPS);
    let local_t = ((target - lengths[idx]) / seg_len).clamp(0.0, 1.0);
    let p = add(pts[idx], scale(sub(pts[idx + 1], pts[idx]), local_t));
    let tan = unit(sub(pts[idx + 1], pts[idx]));
    (p, tan)
}

fn profile_2d(shape: &str, w: f64, h: f64) -> Vec<[f64; 2]> {
    let hw = (w * 0.5).max(0.05);
    let h = h.max(0.05);
    match shape {
        "Flat" => vec![[-hw, 0.0], [hw, 0.0], [hw, h], [-hw, h]],
        "ComfortFit" => {
            let mut pts = Vec::with_capacity(20);
            for i in 0..=8 {
                let a = PI * (i as f64 / 8.0);
                pts.push([-hw * a.cos(), -0.18 * h * a.sin()]);
            }
            for i in 0..=8 {
                let a = PI * (1.0 - i as f64 / 8.0);
                pts.push([-hw * a.cos(), h * a.sin()]);
            }
            pts
        }
        "KnifeEdge" => vec![[-hw, 0.0], [hw, 0.0], [hw, h * 0.35], [0.0, h], [-hw, h * 0.35]],
        "Round" => (0..16)
            .map(|i| {
                let a = TAU * (i as f64 / 16.0);
                [hw * a.cos(), h * 0.5 + h * 0.5 * a.sin()]
            })
            .collect(),
        _ => {
            // HalfRound (D-profile)
            let mut pts = vec![[-hw, 0.0], [hw, 0.0]];
            for i in 1..12 {
                let a = PI * (i as f64 / 12.0);
                pts.push([hw * a.cos(), h * a.sin()]);
            }
            pts
        }
    }
}

fn loft_closed_rings(rings: &[Vec<Vec3>], closed_u: bool) -> Mesh {
    if rings.len() < 2 || rings[0].len() < 3 {
        return Mesh::default();
    }
    let m = rings[0].len();
    let n = rings.len();
    let mut verts = Vec::with_capacity(n * m);
    for ring in rings {
        verts.extend_from_slice(&ring[..m]);
    }
    let mut tris = Vec::new();
    let segs = if closed_u { n } else { n - 1 };
    for i in 0..segs {
        let i_next = (i + 1) % n;
        for j in 0..m {
            let j_next = (j + 1) % m;
            let a = (i * m + j) as u32;
            let b = (i * m + j_next) as u32;
            let c = (i_next * m + j_next) as u32;
            let d = (i_next * m + j) as u32;
            tris.push([a, b, c]);
            tris.push([a, c, d]);
        }
    }
    // Cap ends if open
    if !closed_u {
        let mut c0 = [0.0; 3];
        for p in &rings[0] {
            c0 = add(c0, *p);
        }
        c0 = scale(c0, 1.0 / m as f64);
        let ic0 = verts.len() as u32;
        verts.push(c0);
        for j in 0..m {
            let jn = (j + 1) % m;
            tris.push([ic0, jn as u32, j as u32]);
        }
        let mut c1 = [0.0; 3];
        for p in &rings[n - 1] {
            c1 = add(c1, *p);
        }
        c1 = scale(c1, 1.0 / m as f64);
        let ic1 = verts.len() as u32;
        verts.push(c1);
        let base = ((n - 1) * m) as u32;
        for j in 0..m {
            let jn = (j + 1) % m;
            tris.push([ic1, base + j as u32, base + jn as u32]);
        }
    }
    outward(shapes::weld(&Mesh { vertices: verts, triangles: tris }, 1e-6))
}

/// Signed volume of a closed mesh (positive when its triangles face outward).
fn volume(m: &Mesh) -> f64 {
    m.triangles
        .iter()
        .map(|t| {
            let (a, b, c) = (m.vertices[t[0] as usize], m.vertices[t[1] as usize], m.vertices[t[2] as usize]);
            dot(a, cross(b, c)) / 6.0
        })
        .sum()
}

/// The mesh with its triangles facing out (a slicer reads an inside-out solid as empty).
fn outward(mut m: Mesh) -> Mesh {
    if volume(&m) < 0.0 {
        for t in &mut m.triangles {
            t.swap(1, 2);
        }
    }
    m
}

/// Where the lattice lies: (u, v) ∈ [0, 1]² → base point and outward normal.
enum Target<'a> {
    Plane,
    Rail { points: Vec<Vec3>, lengths: Vec<f64>, center: Vec3 },
    Surface(Srf<'a>),
    Mesh { m: &'a om9_addon_abi::session::SelectedMesh, x: [f64; 2], y: [f64; 2], top: f64 },
}

impl Target<'_> {
    /// Real length of the u and v directions (mm), for strut subdivision and the panel size.
    fn at(&self, e: &Event, u: f64, v: f64, len: f64, bw: f64) -> (Vec3, Vec3) {
        let (u, v) = (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
        let (ux, uy, n) = (unit(e.plane.x), unit(e.plane.y), unit(e.plane.normal()));
        match self {
            Target::Plane => (add(e.plane.origin, add(scale(ux, (u - 0.5) * len), scale(uy, (v - 0.5) * bw))), n),
            Target::Rail { points, lengths, center } => {
                let (pt, tan) = eval_polyline(points, lengths, u);
                let mut radial = sub(pt, *center);
                radial = sub(radial, scale(tan, dot(radial, tan)));
                let out = if norm(radial) > EPS { unit(radial) } else { n };
                let across = unit(cross(tan, out));
                (add(pt, scale(across, (v - 0.5) * bw)), out)
            }
            Target::Surface(srf) => {
                let mut nn = srf.normal_st(u, v);
                if dot(nn, n) < 0.0 {
                    nn = scale(nn, -1.0);
                }
                (srf.at_st(u, v), nn)
            }
            Target::Mesh { m, x, y, top } => {
                // Drop from above the mesh along the CPlane normal; the first hit is the top.
                let probe = add(
                    e.plane.origin,
                    add(add(scale(ux, x[0] + (x[1] - x[0]) * u), scale(uy, y[0] + (y[1] - y[0]) * v)), scale(n, top + 1.0)),
                );
                let dir = scale(n, -1.0);
                let tri = |t: &[u32; 3]| (m.vertices[t[0] as usize], m.vertices[t[1] as usize], m.vertices[t[2] as usize]);
                let mut best: Option<(f64, Vec3)> = None;
                for t in &m.triangles {
                    let (a, b, c) = tri(t);
                    let (e1, e2) = (sub(b, a), sub(c, a));
                    let h = cross(dir, e2);
                    let det = dot(e1, h);
                    if det.abs() < 1e-12 {
                        continue;
                    }
                    let s = sub(probe, a);
                    let bu = dot(s, h) / det;
                    let q = cross(s, e1);
                    let bv = dot(dir, q) / det;
                    let d = dot(e2, q) / det;
                    if (0.0..=1.0).contains(&bu) && bv >= 0.0 && bu + bv <= 1.0 && d > 0.0 && best.is_none_or(|b| d < b.0) {
                        best = Some((d, cross(e1, e2)));
                    }
                }
                let (p, nn) = match best {
                    Some((d, nn)) => (add(probe, scale(dir, d)), nn),
                    // Off the mesh: the nearest point of it.
                    None => m
                        .triangles
                        .iter()
                        .map(|t| {
                            let (a, b, c) = tri(t);
                            let q = closest_on_triangle(probe, a, b, c);
                            (dist(q, probe), q, cross(sub(b, a), sub(c, a)))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, q, nn)| (q, nn))
                        .unwrap_or((probe, n)),
                };
                let nn = if norm(nn) > EPS { unit(nn) } else { n };
                (p, if dot(nn, n) < 0.0 { scale(nn, -1.0) } else { nn })
            }
        }
    }
}

/// A NURBS surface evaluated exactly, else the object's mesh.
fn surface_target<'a>(s: &'a Selected, e: &Event) -> Option<Target<'a>> {
    s.exact.as_ref().and_then(Srf::of).map(Target::Surface).or_else(|| mesh_target(s, e))
}

fn mesh_target<'a>(s: &'a Selected, e: &Event) -> Option<Target<'a>> {
    let m = s.mesh.as_ref().filter(|m| !m.triangles.is_empty())?;
    let (ux, uy, n) = (unit(e.plane.x), unit(e.plane.y), unit(e.plane.normal()));
    let (mut x, mut y, mut top) = ([f64::MAX, f64::MIN], [f64::MAX, f64::MIN], f64::MIN);
    for v in &m.vertices {
        let d = sub(*v, e.plane.origin);
        let (a, b, c) = (dot(d, ux), dot(d, uy), dot(d, n));
        x = [x[0].min(a), x[1].max(a)];
        y = [y[0].min(b), y[1].max(b)];
        top = top.max(c);
    }
    Some(Target::Mesh { m, x, y, top })
}

fn generate_lattice_2d(pattern: &str, u_cells: usize, v_cells: usize) -> Vec<([f64; 2], [f64; 2])> {
    let uc = u_cells.clamp(2, 40);
    let vc = v_cells.clamp(1, 20);
    let mut edges = Vec::new();
    let push_clipped = |edges: &mut Vec<([f64; 2], [f64; 2])>, a: [f64; 2], b: [f64; 2]| {
        let ca = [a[0].clamp(0.0, 1.0), a[1].clamp(0.0, 1.0)];
        let cb = [b[0].clamp(0.0, 1.0), b[1].clamp(0.0, 1.0)];
        if (ca[0] - cb[0]).hypot(ca[1] - cb[1]) > 1e-4 {
            edges.push((ca, cb));
        }
    };

    match pattern {
        "Diamond" => {
            for r in 0..vc {
                for c in 0..uc {
                    let x0 = c as f64 / uc as f64;
                    let x1 = (c + 1) as f64 / uc as f64;
                    let xm = (x0 + x1) * 0.5;
                    let y0 = r as f64 / vc as f64;
                    let y1 = (r + 1) as f64 / vc as f64;
                    let ym = (y0 + y1) * 0.5;
                    push_clipped(&mut edges, [xm, y0], [x1, ym]);
                    push_clipped(&mut edges, [x1, ym], [xm, y1]);
                    push_clipped(&mut edges, [xm, y1], [x0, ym]);
                    push_clipped(&mut edges, [x0, ym], [xm, y0]);
                }
            }
        }
        "Square" => {
            for c in 0..=uc {
                let x = c as f64 / uc as f64;
                for r in 0..vc {
                    push_clipped(&mut edges, [x, r as f64 / vc as f64], [x, (r + 1) as f64 / vc as f64]);
                }
            }
            for r in 0..=vc {
                let y = r as f64 / vc as f64;
                for c in 0..uc {
                    push_clipped(&mut edges, [c as f64 / uc as f64, y], [(c + 1) as f64 / uc as f64, y]);
                }
            }
        }
        "Circle" => {
            for r in 0..vc {
                for c in 0..uc {
                    let cx = (c as f64 + 0.5) / uc as f64;
                    let cy = (r as f64 + 0.5) / vc as f64;
                    let rx = 0.44 / uc as f64;
                    let ry = 0.44 / vc as f64;
                    let segs = 10;
                    for k in 0..segs {
                        let a0 = TAU * (k as f64 / segs as f64);
                        let a1 = TAU * ((k + 1) as f64 / segs as f64);
                        push_clipped(
                            &mut edges,
                            [cx + rx * a0.cos(), cy + ry * a0.sin()],
                            [cx + rx * a1.cos(), cy + ry * a1.sin()],
                        );
                    }
                    // Links to the next ring on the right and above (one piece of metal).
                    if c + 1 < uc {
                        push_clipped(&mut edges, [cx + rx, cy], [cx + 1.0 / uc as f64 - rx, cy]);
                    }
                    if r + 1 < vc {
                        push_clipped(&mut edges, [cx, cy + ry], [cx, cy + 1.0 / vc as f64 - ry]);
                    }
                }
            }
        }
        "Organic" | "VoronoiOrganic" => {
            // Deterministic organic jittered dual-cell network
            let cell_pt = |c: usize, r: usize| -> [f64; 2] {
                let h = ((c * 73856093) ^ (r * 19349663)) as f64;
                let jx = 0.22 * (h * 0.0013).sin();
                let jy = 0.22 * (h * 0.0029).cos();
                [
                    ((c as f64 + 0.5 + jx) / uc as f64).clamp(0.02, 0.98),
                    ((r as f64 + 0.5 + jy) / vc as f64).clamp(0.02, 0.98),
                ]
            };
            for r in 0..vc {
                for c in 0..uc {
                    let p = cell_pt(c, r);
                    if c + 1 < uc {
                        push_clipped(&mut edges, p, cell_pt(c + 1, r));
                    }
                    if r + 1 < vc {
                        push_clipped(&mut edges, p, cell_pt(c, r + 1));
                    }
                    if c + 1 < uc && r + 1 < vc && (c + r) % 2 == 0 {
                        push_clipped(&mut edges, p, cell_pt(c + 1, r + 1));
                    }
                    // The first and last rows reach the edges (the border rails hold them).
                    if r == 0 {
                        push_clipped(&mut edges, p, [p[0], 0.0]);
                    }
                    if r + 1 == vc {
                        push_clipped(&mut edges, p, [p[0], 1.0]);
                    }
                }
            }
        }
        "Filigree" => {
            // Symmetric jewelry scroll + diamond frame
            for r in 0..vc {
                for c in 0..uc {
                    let x0 = c as f64 / uc as f64;
                    let x1 = (c + 1) as f64 / uc as f64;
                    let xm = (x0 + x1) * 0.5;
                    let y0 = r as f64 / vc as f64;
                    let y1 = (r + 1) as f64 / vc as f64;
                    let ym = (y0 + y1) * 0.5;
                    push_clipped(&mut edges, [x0, ym], [xm, y1]);
                    push_clipped(&mut edges, [xm, y1], [x1, ym]);
                    push_clipped(&mut edges, [x1, ym], [xm, y0]);
                    push_clipped(&mut edges, [xm, y0], [x0, ym]);
                    // Inner cross, corner to corner of the diamond (so it is joined to it).
                    push_clipped(&mut edges, [x0, ym], [x1, ym]);
                    push_clipped(&mut edges, [xm, y0], [xm, y1]);
                }
            }
        }
        _ => {
            // Honeycomb (Hexagonal)
            for r in 0..vc {
                for c in 0..uc {
                    let cx = (c as f64 + if r % 2 == 1 { 0.5 } else { 0.0 }) / uc as f64;
                    let cy = (r as f64 + 0.5) / vc as f64;
                    let rx = 0.5 / uc as f64;
                    let ry = 0.58 / vc as f64;
                    let mut hex = [[0.0; 2]; 6];
                    for k in 0..6 {
                        let a = PI / 6.0 + k as f64 * PI / 3.0;
                        hex[k] = [cx + rx * a.cos(), cy + ry * a.sin()];
                    }
                    for k in 0..6 {
                        push_clipped(&mut edges, hex[k], hex[(k + 1) % 6]);
                    }
                }
            }
        }
    }
    edges
}

fn bail_spine_raw(st: &BailState, n: usize) -> Vec<[f64; 2]> {
    let h = st.height.clamp(2.0, 40.0);
    let d = st.depth.clamp(1.5, 25.0);
    let pinch = st.pinch.clamp(0.2, 1.2);
    (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let a = -PI * 0.5 + TAU * t;
            let eff_pinch = if pinch <= 1.0 {
                0.58 + (pinch - 0.2) * (1.0 - 0.58) / 0.8
            } else {
                pinch
            };
            let z = h * 0.5 * (1.0 + a.sin());
            let u = (z / h.max(EPS)).clamp(0.0, 1.0);
            let taper = eff_pinch + (1.0 - eff_pinch) * u;
            match st.style.as_str() {
                "VShape" => {
                    let w_fac = (0.58 + 0.42 * u.powf(0.85)) * (0.75 + 0.25 * taper);
                    [d * 0.5 * w_fac * a.cos(), z]
                }
                "HiddenBail" => {
                    let (c, s) = (a.cos(), a.sin());
                    let y = d * 0.5 * (0.65 + 0.35 * taper) * if c >= 0.0 { c } else { -(-c).powf(0.72) };
                    let zz = h * 0.5 * (1.0 + if s >= 0.0 { s } else { -(-s).powf(0.92) });
                    [y, zz]
                }
                "TaperedOval" => {
                    [d * 0.5 * (0.65 + 0.35 * taper) * a.cos(), z]
                }
                _ => {
                    [d * 0.5 * taper * a.cos(), z]
                }
            }
        })
        .collect()
}

/// The bail's centre line in its plane: (across, up). Scaled so the bail is `height` tall
/// overall (wire included) and its opening is `depth` wide inside the wire (for the chain).
fn bail_spine_2d(st: &BailState, n: usize) -> Vec<[f64; 2]> {
    // Corners rounded (Chaikin, 3 times) so a thick wire does not fold over itself, then
    // evenly spaced again.
    let mut raw = bail_spine_raw(st, n);
    raw.pop();
    for _ in 0..3 {
        let m = raw.len();
        raw = (0..m)
            .flat_map(|i| {
                let (a, b) = (raw[i], raw[(i + 1) % m]);
                [[0.75 * a[0] + 0.25 * b[0], 0.75 * a[1] + 0.25 * b[1]], [0.25 * a[0] + 0.75 * b[0], 0.25 * a[1] + 0.75 * b[1]]]
            })
            .collect();
    }
    let raw = resample_closed(&raw, n);
    let (mut y, mut z) = ([f64::MAX, f64::MIN], [f64::MAX, f64::MIN]);
    for p in &raw {
        y = [y[0].min(p[0]), y[1].max(p[0])];
        z = [z[0].min(p[1]), z[1].max(p[1])];
    }
    let t = st.thickness;
    let (sy, sz) = ((st.depth + t) / (y[1] - y[0]).max(EPS), (st.height - t).max(EPS) / (z[1] - z[0]).max(EPS));
    let mid = (y[0] + y[1]) / 2.0;
    raw.iter().map(|p| [(p[0] - mid) * sy, t / 2.0 + (p[1] - z[0]) * sz]).collect()
}

/// The smallest bend radius along a closed spine (circle through three neighbours).
fn min_bend_radius(p: &[[f64; 2]]) -> f64 {
    let m = p.len();
    (0..m)
        .map(|i| {
            let (a, b, c) = (p[(i + m - 1) % m], p[i], p[(i + 1) % m]);
            let ab = (b[0] - a[0]).hypot(b[1] - a[1]);
            let bc = (c[0] - b[0]).hypot(c[1] - b[1]);
            let ca = (a[0] - c[0]).hypot(a[1] - c[1]);
            let cross = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
            if cross < 1e-12 { f64::INFINITY } else { ab * bc * ca / (2.0 * cross) }
        })
        .fold(f64::INFINITY, f64::min)
}

/// A closed profile resampled to `n` points evenly by length (so no corner is skipped).
fn resample_closed(p: &[[f64; 2]], n: usize) -> Vec<[f64; 2]> {
    let m = p.len();
    let seg = |i: usize| (p[(i + 1) % m][0] - p[i][0]).hypot(p[(i + 1) % m][1] - p[i][1]);
    let total: f64 = (0..m).map(seg).sum();
    let mut out = Vec::with_capacity(n);
    let (mut i, mut acc) = (0usize, 0.0);
    for k in 0..n {
        let target = total * k as f64 / n as f64;
        while i < m - 1 && acc + seg(i) < target {
            acc += seg(i);
            i += 1;
        }
        let t = if seg(i) > 0.0 { ((target - acc) / seg(i)).clamp(0.0, 1.0) } else { 0.0 };
        let (a, b) = (p[i], p[(i + 1) % m]);
        out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
    }
    out
}

fn build_bail_rings(st: &BailState, plane: &Plane, anchor: Vec3, steps: usize) -> Vec<Vec<Vec3>> {
    let spine = bail_spine_2d(st, steps);
    let ux = unit(plane.x);
    let uy = unit(plane.y);
    let uz = unit(plane.normal());
    let h = st.height.max(EPS);
    let mut rings = Vec::with_capacity(steps);
    for i in 0..steps {
        let [yp, zp] = spine[(i + spine.len() - 1) % spine.len()];
        let [y0, z0] = spine[i];
        let [yn, zn] = spine[(i + 1) % spine.len()];
        let p = add(anchor, add(scale(uy, y0), scale(uz, z0)));
        let tan = unit(add(scale(uy, yn - yp), scale(uz, zn - zp)));
        let out_n = unit(cross(ux, tan));
        let frac = (z0 / h).clamp(0.0, 1.0);
        let w = st.width + (st.top_width - st.width) * frac;
        let p2d = resample_closed(&profile_2d(&st.profile, w, st.thickness), 24);
        let (lo, hi) = p2d.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p[1]), hi.max(p[1])));
        let ring: Vec<Vec3> = (0..24)
            .map(|j| {
                // The profile is centred on the spine and exactly `thickness` thick.
                let [px, py] = p2d[j];
                let py = (py - (lo + hi) / 2.0) * st.thickness / (hi - lo).max(EPS);
                add(p, add(scale(ux, px), scale(out_n, py)))
            })
            .collect();
        rings.push(ring);
    }
    rings
}

/// The panel's pattern key as the lattice generator names it.
fn pattern_name(key: &str) -> &'static str {
    match key {
        "diamond" => "Diamond",
        "square" => "Square",
        "circle" => "Circle",
        "organic" => "Organic",
        "filigree" => "Filigree",
        _ => "Honeycomb",
    }
}

/// Signed distance from `p` to a box (center, unit axes, half sizes).
fn box_distance(p: Vec3, c: Vec3, axes: &[Vec3; 3], half: [f64; 3]) -> f64 {
    let d = sub(p, c);
    let q = [dot(d, axes[0]).abs() - half[0], dot(d, axes[1]).abs() - half[1], dot(d, axes[2]).abs() - half[2]];
    norm([q[0].max(0.0), q[1].max(0.0), q[2].max(0.0)]) + q[0].max(q[1]).max(q[2]).min(0.0)
}

/// One closed solid from strut boxes (union on a distance grid, so nodes and overlaps merge
/// and a closed rail has no seam).
fn struts_solid(boxes: &[(Vec3, [Vec3; 3], [f64; 3])], cell: f64) -> Mesh {
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    let reach = |half: [f64; 3]| norm(half);
    for (c, _, half) in boxes {
        let r = reach(*half);
        for i in 0..3 {
            lo[i] = lo[i].min(c[i] - r);
            hi[i] = hi[i].max(c[i] + r);
        }
    }
    let mut cell = cell;
    let dims = |cell: f64| -> [usize; 3] { std::array::from_fn(|i| ((hi[i] - lo[i]) / cell).ceil() as usize + 5) };
    while dims(cell).iter().product::<usize>() > 12_000_000 {
        cell *= 1.25;
    }
    let d = dims(cell);
    let origin = [lo[0] - 2.0 * cell, lo[1] - 2.0 * cell, lo[2] - 2.0 * cell];
    let far = 3.0 * cell;
    let mut g = Grid { origin, cell, dims: d, values: vec![far; d[0] * d[1] * d[2]] };
    for (c, axes, half) in boxes {
        let r = reach(*half) + 2.0 * cell;
        let lo_i: [usize; 3] = std::array::from_fn(|i| (((c[i] - r - origin[i]) / cell).floor().max(0.0)) as usize);
        let hi_i: [usize; 3] = std::array::from_fn(|i| ((((c[i] + r - origin[i]) / cell).ceil()) as usize).min(d[i] - 1));
        for k in lo_i[2]..=hi_i[2] {
            for j in lo_i[1]..=hi_i[1] {
                for i in lo_i[0]..=hi_i[0] {
                    let p = [origin[0] + i as f64 * cell, origin[1] + j as f64 * cell, origin[2] + k as f64 * cell];
                    let v = &mut g.values[(k * d[1] + j) * d[0] + i];
                    let b = box_distance(p, *c, axes, *half);
                    if b < *v {
                        *v = b;
                    }
                }
            }
        }
    }
    let eps_iso = 1e-3 * cell;
    for v in &mut g.values {
        if v.abs() < eps_iso {
            *v = eps_iso;
        }
    }
    drop_specks(sdf::level(&g, 0.0))
}

/// Without the tiny closed specks (and pinhole voids) the level surface leaves at grazing
/// corners: every piece under 0.5 % of the largest one's triangles.
fn drop_specks(m: Mesh) -> Mesh {
    let mut parent: Vec<usize> = (0..m.vertices.len()).collect();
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
    let roots: Vec<usize> = m.triangles.iter().map(|t| root(&mut parent, t[0] as usize)).collect();
    for r in &roots {
        *count.entry(*r).or_default() += 1;
    }
    let big = count.values().copied().max().unwrap_or(0);
    let keep = |r: &usize| count[r] * 200 >= big;
    let triangles = m.triangles.iter().zip(&roots).filter(|(_, r)| keep(r)).map(|(t, _)| *t).collect();
    Mesh { vertices: m.vertices, triangles }
}

pub(crate) fn mesh_pattern(e: &Event) -> om9_addon_abi::session::Reply {
    let pattern = pattern_name(e.text("mp_pattern", "honeycomb"));
    let mode = e.text("mp_target", "auto").to_owned();
    let uc = e.number("mp_u_count", 12.0).round().clamp(2.0, 40.0) as usize;
    let vc = e.number("mp_v_count", 3.0).round().clamp(1.0, 20.0) as usize;
    let bw = e.number("mp_band_width", 6.0).clamp(1.0, 40.0);
    let len = e.number("mp_length", 24.0).clamp(2.0, 120.0);
    let sw = e.number("mp_strut_width", 0.75).clamp(0.4, 4.0);
    let th = e.number("mp_thickness", 1.2).clamp(0.4, 6.0);
    let border = e.flag("mp_border", true);
    let srf = e.selection.iter().find(|s| is_surface_like(s));
    built(e, "Mesh Pattern", "select a ring rail or a surface (or nothing for a flat panel)", || {
        let detected_rail = super::ring_rail_of(e)?;
        let rail_sel: Option<&Selected> = if let Some(ref rr) = detected_rail {
            e.selection.iter().find(|s| s.id == rr.id)
        } else {
            e.selection.iter().find(|s| is_curve_like(s))
        };
        let rail_target = |r: &Selected| {
            let mut points = r.points.clone();
            if r.closed && points.len() > 2 && dist(points[0], points[points.len() - 1]) > 1e-9 {
                points.push(points[0]);
            }
            let lengths = curve_arc_lengths(&points);
            Target::Rail { center: bbox_center(r.bbox), points, lengths }
        };
        let target = match (mode.as_str(), rail_sel, srf) {
            ("surface", _, Some(s)) => surface_target(s, e).ok_or("the selected object has no surface")?,
            ("surface", _, None) => return Err("select a surface or mesh to cover".into()),
            ("rail", Some(r), _) | ("auto", Some(r), None) => rail_target(r),
            ("rail", None, _) => return Err("select a ring rail curve".into()),
            ("auto", _, Some(s)) => surface_target(s, e).unwrap_or(Target::Plane),
            _ => Target::Plane,
        };
        let at = |u: f64, v: f64| target.at(e, u, v, len, bw);
        let mut edges = generate_lattice_2d(pattern, uc, vc);
        if border {
            let steps = (uc * 2).max(16);
            for i in 0..steps {
                let (u0, u1) = (i as f64 / steps as f64, (i + 1) as f64 / steps as f64);
                edges.push(([u0, 0.0], [u1, 0.0]));
                edges.push(([u0, 1.0], [u1, 1.0]));
            }
        }
        let non_rail_note = if matches!(target, Target::Rail { .. }) && detected_rail.is_none() {
            ". Following curve, not a Ring Rail"
        } else {
            ""
        };
        let on = match target {
            Target::Plane => "CPlane",
            Target::Rail { .. } if detected_rail.is_some() => "ring rail",
            Target::Rail { .. } => "curve",
            _ => "surface",
        };
        if !matches!(e.input, om9_addon_abi::session::Input::Enter) {
            // While values change: the strut centre lines only (fast at any count).
            let geo: Vec<Geo> = edges
                .iter()
                .map(|(a, b)| Geo::Line { start: at(a[0], a[1]).0, end: at(b[0], b[1]).0 })
                .collect();
            let n = geo.len();
            return Ok((geo, format!("{pattern} on {on}, {n} struts{non_rail_note}")));
        }
        // Each strut in pieces of at most 0.8 mm, so a curved base is followed (a chord would
        // cut into the finger); each piece a box standing on the base, thickness outward.
        let mut boxes = Vec::new();
        for (a, b) in &edges {
            let (pa, _) = at(a[0], a[1]);
            let (pb, _) = at(b[0], b[1]);
            let k = ((dist(pa, pb) / 0.8).ceil() as usize).clamp(1, 64);
            for i in 0..k {
                let (t0, t1) = (i as f64 / k as f64, (i + 1) as f64 / k as f64);
                let lerp = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                let ([u0, v0], [u1, v1]) = (lerp(t0), lerp(t1));
                let (q0, n0) = at(u0, v0);
                let (q1, n1) = at(u1, v1);
                let l = dist(q0, q1);
                if l < 1e-6 {
                    continue;
                }
                let t = unit(sub(q1, q0));
                let n = add(n0, n1);
                let n = sub(n, scale(t, dot(n, t)));
                if norm(n) < EPS {
                    continue;
                }
                let n = unit(n);
                let w = cross(t, n);
                let c = add(scale(add(q0, q1), 0.5), scale(n, th / 2.0));
                // Half a strut width longer each way: neighbours and nodes overlap, no notches.
                boxes.push((c, [t, w, n], [l / 2.0 + sw / 2.0, sw / 2.0, th / 2.0]));
            }
        }
        if boxes.is_empty() {
            return Err("no struts for these values".into());
        }
        let (mut lo_b, mut hi_b) = ([f64::MAX; 3], [f64::MIN; 3]);
        for (c, _, half) in &boxes {
            let r = norm(*half);
            for i in 0..3 {
                lo_b[i] = lo_b[i].min(c[i] - r);
                hi_b[i] = hi_b[i].max(c[i] + r);
            }
        }
        let target_cell = (sw.min(th) / 3.0).clamp(0.10, 0.35);
        let mut est_cell = target_cell;
        let est_dims = |c: f64| -> [usize; 3] {
            std::array::from_fn(|i| ((hi_b[i] - lo_b[i]) / c).ceil() as usize + 5)
        };
        while est_dims(est_cell).iter().product::<usize>() > 4_000_000 {
            est_cell *= 1.25;
        }
        let d_est = est_dims(est_cell);
        let est_tris = ((d_est[0] * d_est[1] + d_est[1] * d_est[2] + d_est[2] * d_est[0]) * 4)
            .min(d_est[0] * d_est[1] * d_est[2] / 6);
        if est_cell > sw.min(th) * 0.48 || est_tris > 500_000 {
            return Err(format!(
                "lattice struts ({} × {} mm) are too fine for this size (estimated > 500k triangles) — increase Strut Width / Thickness or reduce U/V Repeat",
                fmt(sw),
                fmt(th)
            ));
        }
        let solid = struts_solid(&boxes, est_cell);
        if solid.triangles.is_empty() {
            return Err("the lattice came out empty".into());
        }
        Ok((vec![solid.geo("Mesh Pattern", None, None)], format!("{pattern} on {on}, {} struts{non_rail_note}", edges.len())))
    })
}

pub(crate) fn bail_creator(e: &Event) -> om9_addon_abi::session::Reply {
    let (style, style_label) = match e.text("bl_style", "pear") {
        "rabbit" => ("RabbitEar", "Rabbit Ear"),
        "hidden" => ("HiddenBail", "Hidden"),
        "v" => ("VShape", "V Shape"),
        "oval" => ("TaperedOval", "Tapered Oval"),
        _ => ("StandardPear", "Pear"),
    };
    let (profile, profile_label) = match e.text("bl_profile", "half_round") {
        "flat" => ("Flat", "Flat"),
        "comfort" => ("ComfortFit", "Comfort"),
        "knife" => ("KnifeEdge", "Knife Edge"),
        "round" => ("Round", "Round"),
        _ => ("HalfRound", "Half Round"),
    };
    let height = e.number("bl_height", 8.0).clamp(2.0, 40.0);
    let depth = e.number("bl_depth", 3.0).clamp(1.0, 25.0);
    let req_thickness = e.number("bl_thickness", 1.1).clamp(0.3, 5.0);
    let st = BailState {
        style: style.into(),
        profile: profile.into(),
        height,
        width: e.number("bl_width", 3.2).clamp(0.6, 20.0),
        top_width: e.number("bl_top_width", 4.2).clamp(0.6, 24.0),
        depth,
        // The wire can not be thicker than the bail leaves room for.
        thickness: req_thickness.min(0.4 * height).min(depth).max(0.3),
        pinch: e.number("bl_pinch", 55.0).clamp(20.0, 120.0) / 100.0,
    };
    let min_nonadj_clearance = |sp: &[[f64; 2]], thick: f64| -> f64 {
        let m = sp.len();
        let mut acc = vec![0.0; m + 1];
        for i in 0..m {
            let a = sp[i];
            let b = sp[(i + 1) % m];
            acc[i + 1] = acc[i] + (b[0] - a[0]).hypot(b[1] - a[1]);
        }
        let total = acc[m];
        let skip = (2.2 * thick).max(0.8);
        let mut best = f64::INFINITY;
        for i in 0..m {
            for j in (i + 1)..m {
                let arc_d = (acc[j] - acc[i]).min(total - (acc[j] - acc[i]));
                if arc_d < skip {
                    continue;
                }
                let d = (sp[j][0] - sp[i][0]).hypot(sp[j][1] - sp[i][1]);
                if d < best {
                    best = d;
                }
            }
        }
        best
    };
    // B12: Keep a strict >= 0.30 mm castable wire floor (matching om9_addon.toml min = 0.3).
    // Refuse if geometry would require wire < 0.30 mm; otherwise note any reduction explicitly.
    let mut st = st;
    let mut bail_too_tight = false;
    for _ in 0..8 {
        let sp = bail_spine_2d(&st, 64);
        let r = min_bend_radius(&sp);
        let clr = min_nonadj_clearance(&sp, st.thickness);
        let max_t = (1.75 * r).min(0.90 * clr);
        if st.thickness <= max_t + 1e-4 {
            bail_too_tight = false;
            break;
        }
        if max_t < 0.30 - 1e-4 {
            bail_too_tight = true;
            break;
        }
        st.thickness = max_t.max(0.30);
    }
    let wire_note = if st.thickness < req_thickness - 0.01 {
        format!(
            ". Wire reduced from {} to {} mm to avoid self-intersection",
            fmt(req_thickness),
            fmt(st.thickness)
        )
    } else {
        String::new()
    };
    let n = unit(e.plane.normal());
    // On the selected pendant: the middle of its top along the CPlane normal, sunk half a wire
    // into it so the two join; else at the CPlane origin.
    let anchor = if e.selection.is_empty() {
        e.plane.origin
    } else {
        let [lo, hi] = selection_bbox(&e.selection, e.plane.origin);
        let corners = (0..8).map(|k| [if k & 1 == 0 { lo[0] } else { hi[0] }, if k & 2 == 0 { lo[1] } else { hi[1] }, if k & 4 == 0 { lo[2] } else { hi[2] }]);
        let top = corners.map(|c| dot(sub(c, e.plane.origin), n)).fold(f64::MIN, f64::max);
        let c = bbox_center([lo, hi]);
        add(c, scale(n, top - dot(sub(c, e.plane.origin), n) - st.thickness / 2.0))
    };
    built(e, "Bail Creator", "select the pendant (optional)", || {
        let loops: Vec<Vec<Vec<Vec3>>> = if st.style == "RabbitEar" {
            // Two loops side by side, 0.1 mm apart: two closed shells (overlapping loops would
            // leave internal faces), both standing on the pendant.
            let ux = unit(e.plane.x);
            let shift = st.width.max(st.top_width) / 2.0 + 0.05;
            vec![
                build_bail_rings(&st, &e.plane, add(anchor, scale(ux, -shift)), 48),
                build_bail_rings(&st, &e.plane, add(anchor, scale(ux, shift)), 48),
            ]
        } else {
            vec![build_bail_rings(&st, &e.plane, anchor, 64)]
        };
        let mut body = Mesh::default();
        for rings in &loops {
            body.append(&loft_closed_rings(rings, true));
        }
        if bail_too_tight {
            return Err("bail loop is too tight for the wire thickness — increase Opening Depth or reduce Height/Thickness".into());
        }
        if body.triangles.is_empty() {
            return Err("no bail for these values".into());
        }
        if matches!(e.input, om9_addon_abi::session::Input::Enter) && super::has_self_intersection(&body) {
            return Err("bail wire self-intersects for these dimensions — increase Opening Depth or reduce Height/Thickness".into());
        }
        // Each loop is an OM9 solid through its rings (the mesh stays as display).
        let name = format!("Bail {}", st.style);
        let solids = loops
            .iter()
            .map(|rings| {
                let shown = loft_closed_rings(rings, true).geo(&name, None, None);
                super::body::pipe_with(rings, true, true, super::body::KINK_DEG, false, shown)
            })
            .collect::<Option<Vec<Geo>>>()
            .ok_or("bail surfaces")?;
        Ok((
            solids,
            format!(
                "{style_label} / {profile_label}, height {} mm, opening {} mm, wire {} mm{wire_note}",
                fmt(st.height),
                fmt(st.depth),
                fmt(st.thickness)
            ),
        ))
    })
}
