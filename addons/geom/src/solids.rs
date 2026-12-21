// SPDX-License-Identifier: LGPL-2.1-or-later
//! Exact metal parts and cutters for the Gem, Setting and Cutter menus: prongs, beads,
//! bezels, gem cutters, tubes, as NURBS B-Reps the kernel sews into solids. Like Matrix (and
//! Rhino) they are smooth: a round prong is a true cylinder with a true dome, never a 24-sided
//! prism, so a Boolean with a ring leaves a round hole.
use crate::exact::{self, H, Nc};
use om9_addon_abi::session::{Geo, Vec3, add, cross, dist, scale, sub, unit};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// A right-handed frame: `o` origin, `x`, `y` across, `z` the axis.
#[derive(Clone, Copy, Debug)]
pub struct Axes {
    pub o: Vec3,
    pub x: Vec3,
    pub y: Vec3,
    pub z: Vec3,
}

impl Axes {
    /// The frame at `o` with axis `z` and `x` (made square to `z`).
    pub fn new(o: Vec3, z: Vec3, x: Vec3) -> Axes {
        let z = unit(z);
        let mut x = sub(x, scale(z, om9_addon_abi::session::dot(x, z)));
        if om9_addon_abi::session::norm(x) < 1e-9 {
            x = if z[0].abs() < 0.9 { cross(z, [1.0, 0.0, 0.0]) } else { cross(z, [0.0, 1.0, 0.0]) };
        }
        let x = unit(x);
        Axes { o, x, y: cross(z, x), z }
    }
    pub fn at(&self, p: Vec3) -> Vec3 {
        add(self.o, add(scale(self.x, p[0]), add(scale(self.y, p[1]), scale(self.z, p[2]))))
    }
}

fn hw(p: Vec3, w: f64) -> H {
    [p[0] * w, p[1] * w, p[2] * w, w]
}

/// The surface swept by `profile` (control points in the frame's `(r, ·, z)`: x is the
/// distance from the axis, z the height) turning once round the frame's axis: exact.
pub fn revolve(profile: &Nc, f: &Axes) -> Geo {
    let ring = exact::arc([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 1.0, TAU);
    let rows: Vec<Vec<H>> = profile
        .points
        .iter()
        .map(|q| {
            let (r, z, wq) = (q[0] / q[3], q[2] / q[3], q[3]);
            ring.points
                .iter()
                .map(|c| {
                    let (cx, cy, wc) = (c[0] / c[3], c[1] / c[3], c[3]);
                    hw(f.at([r * cx, r * cy, z]), wq * wc)
                })
                .collect()
        })
        .collect();
    exact::surface(&rows, [profile.degree, 2], [profile.knots.clone(), ring.knots.clone()])
}

/// A straight profile piece from `(r0, z0)` to `(r1, z1)`.
fn seg(a: [f64; 2], b: [f64; 2]) -> Nc {
    Nc {
        degree: 1,
        points: vec![hw([a[0], 0.0, a[1]], 1.0), hw([b[0], 0.0, b[1]], 1.0)],
        knots: vec![0.0, 0.0, 1.0, 1.0],
    }
}

/// A body of revolution from a profile polyline `(r, z)` that starts and ends on the axis
/// (`r = 0`): one face per piece off the axis. A cylinder, cone, gem cutter.
pub fn revolved_solid(profile: &[[f64; 2]], f: &Axes) -> Option<Geo> {
    if profile.len() < 3 {
        return None;
    }
    let faces: Vec<Geo> = profile
        .windows(2)
        .filter(|w| dist([w[0][0], w[0][1], 0.0], [w[1][0], w[1][1], 0.0]) > 1e-9)
        .filter(|w| w[0][0].abs() > 1e-12 || w[1][0].abs() > 1e-12)
        .map(|w| revolve(&seg(w[0], w[1]), f))
        .collect();
    Some(Geo::Brep { faces, solid: true, display: None })
}

/// A round prong (or wire): a cylinder of radius `r` along the axis from `z0` to `z1`, a flat
/// foot, and at the top a dome `dome` high (0: flat top).
pub fn prong(f: &Axes, r: f64, z0: f64, z1: f64, dome: f64) -> Option<Geo> {
    if r <= 0.0 || z1 <= z0 {
        return None;
    }
    let mut faces = vec![
        revolve(&seg([0.0, z0], [r, z0]), f),
        revolve(&seg([r, z0], [r, z1]), f),
    ];
    if dome > 1e-9 {
        // A quarter ellipse from the rim up to the tip: rational quadratic, exact.
        let w = std::f64::consts::FRAC_1_SQRT_2;
        faces.push(revolve(
            &Nc {
                degree: 2,
                points: vec![hw([r, 0.0, z1], 1.0), hw([r, 0.0, z1 + dome], w), hw([0.0, 0.0, z1 + dome], 1.0)],
                knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            },
            f,
        ));
    } else {
        faces.push(revolve(&seg([r, z1], [0.0, z1]), f));
    }
    Some(Geo::Brep { faces, solid: true, display: None })
}

/// A prong whose side tapers from radius `rb` at `z0` to `r` at `z1 - dome`, its top a dome
/// `dome` high (0: flat): Prong Editor, Prong on Surface.
pub fn tapered_prong(f: &Axes, r: f64, rb: f64, z0: f64, z1: f64, dome: f64) -> Option<Geo> {
    let top = z1 - dome.max(0.0);
    if r <= 0.0 || rb <= 0.0 || top <= z0 {
        return None;
    }
    let mut faces = vec![revolve(&seg([0.0, z0], [rb, z0]), f), revolve(&seg([rb, z0], [r, top]), f)];
    if dome > 1e-9 {
        let w = std::f64::consts::FRAC_1_SQRT_2;
        faces.push(revolve(
            &Nc {
                degree: 2,
                points: vec![hw([r, 0.0, top], 1.0), hw([r, 0.0, z1], w), hw([0.0, 0.0, z1], 1.0)],
                knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            },
            f,
        ));
    } else {
        faces.push(revolve(&seg([r, top], [0.0, top]), f));
    }
    Some(Geo::Brep { faces, solid: true, display: None })
}
/// A ball (bead, prong ball) of radius `r`: one exact NURBS sphere.
pub fn sphere(center: Vec3, r: f64) -> Option<Geo> {
    if r <= 0.0 {
        return None;
    }
    // Two hemispheres meeting at the equator (one closed face does not make a shell).
    let low = exact::arc([0.0; 3], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0], r, FRAC_PI_2);
    let high = exact::arc([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], r, FRAC_PI_2);
    let f = Axes::new(center, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    Some(Geo::Brep { faces: vec![revolve(&low, &f), revolve(&high, &f)], solid: true, display: None })
}

/// A ring of round wire (a torus): radius `big` round the axis, wire radius `small`.
pub fn torus(f: &Axes, big: f64, small: f64) -> Option<Geo> {
    if small <= 0.0 || big <= small {
        return None;
    }
    // The outer and inner halves of the wire, each one face.
    let outer = exact::arc([big, 0.0, 0.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0], small, PI);
    let inner = exact::arc([big, 0.0, 0.0], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], small, PI);
    Some(Geo::Brep { faces: vec![revolve(&outer, f), revolve(&inner, f)], solid: true, display: None })
}

/// A flat face inside the closed curve `c` (lying in a plane with normal `n`).
pub fn planar_face(c: &Nc, n: Vec3) -> Geo {
    planar_face_with_holes(c, &[], n)
}

/// The ruled face between two closed curves of the same degree and knots.
fn ruled(a: &Nc, b: &Nc) -> Geo {
    let mut ab = [a.clone(), b.clone()];
    if a.degree != b.degree || a.knots != b.knots {
        exact::make_compatible(&mut ab);
    }
    let [a, b] = ab;
    let rows: Vec<Vec<H>> = (0..a.points.len()).map(|i| vec![a.points[i], b.points[i]]).collect();
    exact::surface(&rows, [a.degree, 1], [a.knots.clone(), vec![0.0, 0.0, 1.0, 1.0]])
}

/// A cup (bezel): the walls through closed `outer` sections and `inner` sections, top to
/// bottom, the first and last of each in one plane; flat rims close the top and the bottom.
pub fn cup(outer: &[Nc], inner: &[Nc], axis: Vec3) -> Option<Geo> {
    if outer.len() < 2 || inner.len() < 2 {
        return None;
    }
    let mut faces: Vec<Geo> = outer.windows(2).map(|w| ruled(&w[0], &w[1])).collect();
    faces.extend(inner.windows(2).map(|w| ruled(&w[0], &w[1])));
    faces.push(planar_face_with_holes(&outer[0], &[&inner[0]], axis));
    faces.push(planar_face_with_holes(&outer[outer.len() - 1], &[&inner[inner.len() - 1]], axis));
    Some(Geo::Brep { faces, solid: true, display: None })
}

/// A frame wall (halo frame, fancy bezel): the band between a closed `outer` and `inner`
/// outline (world points, in one plane), dropped by `drop`: two ruled walls and flat rims.
pub fn band(outer: &[Vec3], inner: &[Vec3], drop: Vec3) -> Option<Geo> {
    let o = outline_curve(outer)?;
    let i = outline_curve(inner)?;
    let n = unit(drop);
    let (ob, ib) = (scaled(&o, [0.0; 3], 1.0, drop), scaled(&i, [0.0; 3], 1.0, drop));
    Some(Geo::Brep {
        faces: vec![
            ruled(&o, &ob),
            ruled(&i, &ib),
            planar_face_with_holes(&o, &[&i], n),
            planar_face_with_holes(&ob, &[&ib], n),
        ],
        solid: true,
        display: None,
    })
}

/// A flat face inside `c` with `holes` cut out.
pub fn planar_face_with_holes(c: &Nc, holes: &[&Nc], n: Vec3) -> Geo {
    let pts: Vec<Vec3> = (0..=64).filter_map(|i| crate::eval_geo(&c.to_geo(), i as f64 / 64.0)).collect();
    let mid = scale(pts.iter().fold([0.0; 3], |a, &p| add(a, p)), 1.0 / pts.len().max(1) as f64);
    let far = pts.iter().map(|&p| dist(p, mid)).fold(0.0f64, f64::max) + 1.0;
    let f = Axes::new(mid, n, [1.0, 0.0, 0.0]);
    let corner = |a: f64, b: f64| f.at([a * far, b * far, 0.0]);
    let plane = Geo::Surface {
        degree: [1, 1],
        size: [2, 2],
        points: vec![corner(-1.0, -1.0), corner(-1.0, 1.0), corner(1.0, -1.0), corner(1.0, 1.0)],
        weights: Vec::new(),
        knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
    };
    let mut loops = vec![vec![c.to_geo()]];
    loops.extend(holes.iter().map(|h| vec![h.to_geo()]));
    Geo::Trimmed { surface: Box::new(plane), loops, display: None }
}

/// A solid through closed `sections` stacked one above the other (copies of one curve,
/// scaled and moved: they share degree and knots): ruled faces between neighbours, and flat
/// caps on the first and last unless they shrink to a point. Fancy gem cutters (oval, pear,
/// emerald) and bezels of fancy stones.
pub fn stack(sections: &[Nc], axis: Vec3) -> Option<Geo> {
    if sections.len() < 2 {
        return None;
    }
    let mut sections = sections.to_vec();
    exact::make_compatible(&mut sections);
    let sections = &sections[..];
    let (deg, kn, n) = (sections[0].degree, sections[0].knots.clone(), sections[0].points.len());
    let point_like = |s: &Nc| {
        let p0 = exact::euclid(s.points[0]);
        s.points.iter().all(|&q| dist(exact::euclid(q), p0) < 1e-9)
    };
    let mut faces = Vec::new();
    for w in sections.windows(2) {
        if point_like(&w[0]) && point_like(&w[1]) {
            continue;
        }
        let rows: Vec<Vec<H>> = (0..n).map(|i| vec![w[0].points[i], w[1].points[i]]).collect();
        faces.push(exact::surface(&rows, [deg, 1], [kn.clone(), vec![0.0, 0.0, 1.0, 1.0]]));
    }
    let (first, last) = (&sections[0], &sections[sections.len() - 1]);
    if !point_like(first) {
        faces.push(planar_face(first, axis));
    }
    if !point_like(last) {
        faces.push(planar_face(last, axis));
    }
    Some(Geo::Brep { faces, solid: true, display: None })
}

/// A closed outline (world points) as one smooth NURBS curve with its sharp corners kept.
pub fn outline_curve(points: &[Vec3]) -> Option<Nc> {
    let g = crate::deform::smooth_with_corners(points, true, 25.0)?;
    Nc::from_geo(&g)
}

/// The same curve scaled about `center` by `k` and moved by `shift`.
pub fn scaled(c: &Nc, center: Vec3, k: f64, shift: Vec3) -> Nc {
    Nc {
        degree: c.degree,
        knots: c.knots.clone(),
        points: c
            .points
            .iter()
            .map(|q| {
                let p = add(add(center, scale(sub(exact::euclid(*q), center), k)), shift);
                hw(p, q[3])
            })
            .collect(),
    }
}

/// A round tube (bezel wall, gallery ring) from `z0` to `z1`: inner radius `ri`, outer `ro`.
pub fn tube(f: &Axes, ri: f64, ro: f64, z0: f64, z1: f64) -> Option<Geo> {
    if ri <= 0.0 || ro <= ri || z1 <= z0 {
        return None;
    }
    let faces = [
        seg([ri, z0], [ro, z0]),
        seg([ro, z0], [ro, z1]),
        seg([ro, z1], [ri, z1]),
        seg([ri, z1], [ri, z0]),
    ]
    .iter()
    .map(|s| revolve(s, f))
    .collect();
    Some(Geo::Brep { faces, solid: true, display: None })
}

/// A box `size` centered across the frame's x/y, from `z0` to `z1` along its axis.
pub fn block(f: &Axes, sx: f64, sy: f64, z0: f64, z1: f64) -> Option<Geo> {
    let (a, b) = (sx / 2.0, sy / 2.0);
    let pts = [[-a, -b], [a, -b], [a, b], [-a, b]];
    let line = |z: f64| Nc {
        degree: 1,
        points: pts.iter().chain(std::iter::once(&pts[0])).map(|q| hw(f.at([q[0], q[1], z]), 1.0)).collect(),
        knots: vec![0.0, 0.0, 0.25, 0.5, 0.75, 1.0, 1.0],
    };
    stack(&[line(z0), line(z1)], f.z)
}

/// The exact part when it could be built, carrying `mesh` (a named [`Geo::Mesh`], with its
/// layer) as its display: the host names the object and picks its layer from it, and a build
/// without the B-Rep kernel shows it. Otherwise the mesh itself.
pub fn exact_or(exact: Option<Geo>, mesh: Geo) -> Geo {
    match exact {
        Some(Geo::Brep { faces, solid, .. }) => Geo::Brep { faces, solid, display: Some(Box::new(mesh)) },
        _ => mesh,
    }
}

/// [`Axes`] from an add-on mesh frame.
pub fn axes_of(f: &crate::mesh::Frame) -> Axes {
    Axes::new(f.origin, f.z, f.x)
}

/// A frustum (azure, bright-cut opening) along the frame's axis from radius `r0` at `z0` to
/// `r1` at `z1`; `square`: a square one whose sides touch those circles.
pub fn frustum(f: &Axes, r0: f64, z0: f64, r1: f64, z1: f64, square: bool) -> Option<Geo> {
    if r0 <= 0.0 || r1 <= 0.0 || (z1 - z0).abs() < 1e-9 {
        return None;
    }
    if !square {
        let (lo, hi) = if z0 < z1 { ((r0, z0), (r1, z1)) } else { ((r1, z1), (r0, z0)) };
        return revolved_solid(&[[0.0, lo.1], [lo.0, lo.1], [hi.0, hi.1], [0.0, hi.1]], f);
    }
    let sq = |r: f64, z: f64| Nc {
        degree: 1,
        points: [[-r, -r], [r, -r], [r, r], [-r, r], [-r, -r]].iter().map(|q| hw(f.at([q[0], q[1], z]), 1.0)).collect(),
        knots: vec![0.0, 0.0, 0.25, 0.5, 0.75, 1.0, 1.0],
    };
    stack(&[sq(r0, z0), sq(r1, z1)], f.z)
}
/// How a pipe ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    Flat,
    /// A half ball (a prong tip).
    Round,
}

/// The surface of `profile` turned `angle` about the frame's axis, from its x axis.
fn revolve_part(profile: &Nc, f: &Axes, angle: f64) -> Geo {
    let ring = exact::arc([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 1.0, angle);
    let rows: Vec<Vec<H>> = profile
        .points
        .iter()
        .map(|q| {
            let (r, z, wq) = (q[0] / q[3], q[2] / q[3], q[3]);
            ring.points.iter().map(|c| hw(f.at([r * c[0] / c[3], r * c[1] / c[3], z]), wq * c[3])).collect()
        })
        .collect();
    exact::surface(&rows, [profile.degree, 2], [profile.knots.clone(), ring.knots.clone()])
}

fn domain(c: &Nc) -> (f64, f64) {
    (c.knots[c.degree], c.knots[c.knots.len() - c.degree - 1])
}

fn tangent(c: &Nc, u: f64) -> Vec3 {
    let (a, b) = domain(c);
    let h = (b - a) * 1e-5;
    let (u0, u1) = ((u - h).max(a), (u + h).min(b));
    unit(sub(c.eval(u1), c.eval(u0)))
}

/// A round wire of radius `r` along `rail` (a prong of a head, a gallery rail): the tube in
/// two halves, and on an open rail its two ends. Exact up to the sweep's 0.001 mm.
pub fn pipe(rail: &Nc, r: f64, start: End, end: End) -> Option<Geo> {
    use crate::sweep;
    if r <= 0.0 {
        return None;
    }
    let closed = rail.closed(1e-6);
    if closed {
        return closed_pipe(rail, r);
    }
    let (a, b) = domain(rail);
    let p0 = rail.eval(a);
    let t0 = tangent(rail, a);
    let f0 = Axes::new(p0, t0, [0.0, 0.0, 1.0]);
    let half = |from: Vec3, to: Vec3| exact::arc(p0, from, to, r, PI);
    let sections = [half(f0.x, f0.y), half(scale(f0.x, -1.0), scale(f0.y, -1.0))];
    let o = sweep::Options { closed, ..Default::default() };
    let mut faces = Vec::new();
    let mut ends = Vec::new();
    for s in &sections {
        let sw = sweep::sweep1(rail, std::slice::from_ref(s), &o).ok()?;
        // Where this half's start meets the end of the rail: the far end's seam point.
        ends.push(exact::euclid(sw.rows[sw.rows.len() - 1][0]));
        faces.push(sw.geo());
    }
    if !closed {
        let p1 = rail.eval(b);
        let t1 = tangent(rail, b);
        for (at, dir, x, kind) in [(p0, scale(t0, -1.0), f0.x, start), (p1, t1, sub(ends[0], p1), end)] {
            let fr = Axes::new(at, dir, x);
            // Its x axis on the seam, so the two halves of the end meet the tube's halves.
            let fr = Axes { y: scale(fr.y, if om9_addon_abi::session::dot(cross(fr.x, fr.y), dir) > 0.0 { 1.0 } else { -1.0 }), ..fr };
            let prof = match kind {
                End::Flat => seg([0.0, 0.0], [r, 0.0]),
                End::Round => exact::arc([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], r, FRAC_PI_2).reversed(),
            };
            let turned = Axes { x: scale(fr.x, -1.0), y: scale(fr.y, -1.0), ..fr };
            faces.push(revolve_part(&prof, &fr, PI));
            faces.push(revolve_part(&prof, &turned, PI));
        }
    }
    Some(Geo::Brep { faces, solid: true, display: None })
}

/// A round wire along a closed rail (gallery ring, wire ring): two half-tube faces on the
/// rail's own control net, each control point carrying the half circle square to the rail
/// there (in the rail's plane: its loop normal), as Rhino's Pipe keeps the rail's structure.
/// A station-fitted sweep all the way round gave hundreds of uneven spans that the kernel's
/// mesher could spin on for minutes; this net is regular, and both faces close on themselves
/// where the rail does.
fn closed_pipe(rail: &Nc, r: f64) -> Option<Geo> {
    let q = rail.degree;
    let up = exact::loop_normal(rail).unwrap_or([0.0, 0.0, 1.0]);
    let n = rail.points.len();
    if n < q + 1 {
        return None;
    }
    let mut halves: [Vec<Vec<H>>; 2] = [Vec::with_capacity(n), Vec::with_capacity(n)];
    let mut kv = Vec::new();
    for i in 0..n {
        let t: f64 = (1..=q).map(|k| rail.knots[i + k]).sum::<f64>() / q as f64;
        let w = rail.points[i][3];
        let at = exact::euclid(rail.points[i]);
        let f = Axes::new(at, tangent(rail, t), up);
        for (h, (from, to)) in [(f.x, f.y), (scale(f.x, -1.0), scale(f.y, -1.0))].into_iter().enumerate() {
            let arc = exact::arc(at, from, to, r, PI);
            kv = arc.knots.clone();
            halves[h].push(arc.points.iter().map(|p| [p[0] * w, p[1] * w, p[2] * w, p[3] * w]).collect());
        }
    }
    let faces = halves.iter().map(|rows| exact::surface(rows, [q, 2], [rail.knots.clone(), kv.clone()])).collect();
    Some(Geo::Brep { faces, solid: true, display: None })
}

/// A smooth rail through `points` (a polyline's corners rounded off: its control points),
/// degree 2, or a closed periodic-looking one when `closed`.
pub fn rail_through(points: &[Vec3], closed: bool) -> Option<Nc> {
    if closed {
        return outline_curve(points);
    }
    let g = crate::interpolate(points, 3.min(points.len().saturating_sub(1)).max(1), false)?;
    Nc::from_geo(&g)
}
/// A channel cutter: polygon `sections` (the same corner count, one per station along a line
/// of stones) joined by smooth rails, one through each corner, and ruled walls between
/// neighbouring rails, so the channel bends smoothly with the line, not in facets; flat ends
/// on an open line.
pub fn rail_loft(sections: &[Vec<Vec3>], closed: bool) -> Option<Geo> {
    let k = sections.first()?.len();
    if k < 3 || sections.iter().any(|s| s.len() != k) || sections.len() < 2 {
        return None;
    }
    let rails: Vec<Nc> = (0..k)
        .map(|j| {
            let pts: Vec<Vec3> = sections.iter().map(|s| s[j]).collect();
            let deg = 3.min(pts.len() - 1).max(1);
            crate::interpolate(&pts, deg, closed).and_then(|g| Nc::from_geo(&g))
        })
        .collect::<Option<_>>()?;
    let mut faces: Vec<Geo> = (0..k).map(|j| ruled(&rails[j], &rails[(j + 1) % k])).collect();
    if !closed {
        for s in [&sections[0], &sections[sections.len() - 1]] {
            let mut poly: Vec<H> = s.iter().map(|&p| hw(p, 1.0)).collect();
            poly.push(poly[0]);
            let n = poly.len();
            let mut knots = vec![0.0, 0.0];
            knots.extend((1..n - 1).map(|i| i as f64 / (n - 1) as f64));
            knots.extend([1.0, 1.0]);
            let c = Nc { degree: 1, points: poly, knots };
            let nrm = crate::exact::loop_normal(&c)?;
            faces.push(planar_face(&c, nrm));
        }
    }
    Some(Geo::Brep { faces, solid: true, display: None })
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::nurbs::Srf;

    #[test]
    fn prong_is_a_true_cylinder_and_dome() {
        let f = Axes::new([1.0, 2.0, 3.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let Some(Geo::Brep { faces, solid: true, .. }) = prong(&f, 0.4, -0.5, 2.0, 0.4) else { panic!() };
        let side = Srf::of(&faces[1]).unwrap();
        let dome = Srf::of(&faces[2]).unwrap();
        for i in 0..=40 {
            for j in 0..=8 {
                let p = side.at_st(i as f64 / 40.0, j as f64 / 8.0);
                assert!(((p[0] - 1.0).hypot(p[1] - 2.0) - 0.4).abs() < 1e-9);
                let q = dome.at_st(j as f64 / 8.0, i as f64 / 40.0);
                let rr = (q[0] - 1.0).hypot(q[1] - 2.0);
                assert!(((rr / 0.4).powi(2) + ((q[2] - 5.0) / 0.4).powi(2) - 1.0).abs() < 1e-9);
            }
        }
        let Some(Geo::Brep { faces, .. }) = sphere([0.0; 3], 1.5) else { panic!() };
        for face in &faces {
            let s = Srf::of(face).unwrap();
            for i in 0..=20 {
                for j in 0..=20 {
                    let p = s.at_st(i as f64 / 20.0, j as f64 / 20.0);
                    assert!((p[0].hypot(p[1]).hypot(p[2]) - 1.5).abs() < 1e-9);
                }
            }
        }
        let _ = FRAC_PI_2;
    }

    #[test]
    fn pipe_is_round_along_its_rail() {
        let rail = rail_through(&[[3.0, 0.0, 1.0], [3.0, 0.0, 0.0], [1.6, 0.0, -3.0]], false).unwrap();
        let Some(Geo::Brep { faces, .. }) = pipe(&rail, 0.4, End::Round, End::Flat) else { panic!() };
        assert_eq!(faces.len(), 6);
        for face in &faces[..2] {
            let s = Srf::of(face).unwrap();
            for i in 0..=30 {
                for j in 0..=6 {
                    let p = s.at_st(i as f64 / 30.0, j as f64 / 6.0);
                    let d = dist(p, rail.eval(rail.closest(p)));
                    assert!((d - 0.4).abs() < 2e-3, "{d}");
                }
            }
        }
    }
}
