// SPDX-License-Identifier: LGPL-2.1-or-later
//! Rhino's MoveFace on an exact body: one face moves, and the faces next to it follow, each
//! still exact. A flat neighbour keeps its outline with the shared corners moved; a neighbour
//! made of straight rulings that end on the moved face (the wall of a cylinder, a cone, an
//! extrusion) has its rulings end at the new place. A neighbour that could follow only by
//! bending (a fillet along the edge, a freeform face) refuses, so a solid never turns into
//! triangles or opens up.
use crate::exact::Nc;
use crate::nurbs::Srf;
use om9_addon_abi::session::{Geo, Vec3, add, cross, dist, dot, scale, sub, unit};

/// A face: its surface, its boundary loops, and whether it is its whole surface.
struct Face {
    surface: Geo,
    loops: Vec<Vec<Nc>>,
    whole: bool,
}

fn read(face: &Geo) -> Option<Face> {
    let (surface, loops, whole) = match face {
        Geo::Surface { .. } => (face.clone(), vec![crate::pocket::boundary(&Srf::of(face)?)], true),
        Geo::Trimmed { surface, loops, .. } => ((**surface).clone(), loops.clone(), false),
        _ => return None,
    };
    let loops = loops.iter().map(|l| l.iter().map(Nc::from_geo).collect::<Option<Vec<_>>>()).collect::<Option<_>>()?;
    Some(Face { surface, loops, whole })
}

impl Face {
    fn curves(&self) -> impl Iterator<Item = &Nc> {
        self.loops.iter().flatten()
    }
    fn geo(self) -> Geo {
        if self.whole {
            return self.surface;
        }
        Geo::Trimmed {
            surface: Box::new(self.surface),
            loops: self.loops.iter().map(|l| l.iter().map(Nc::to_geo).collect()).collect(),
            display: None,
        }
    }
    /// The unit normal when the face is flat.
    fn flat(&self, tol: f64) -> Option<Vec3> {
        let s = Srf::of(&self.surface)?;
        let n = unit(s.normal_st(0.5, 0.5));
        (dot(n, n) > 0.5 && s.points.iter().all(|p| dot(sub(*p, s.points[0]), n).abs() <= tol)).then_some(n)
    }
}

fn samples(c: &Nc, n: usize) -> impl Iterator<Item = Vec3> + '_ {
    (0..=n).map(move |i| c.eval(i as f64 / n as f64))
}

fn moved(c: &Nc, by: Vec3) -> Nc {
    let mut c = c.clone();
    for p in &mut c.points {
        for i in 0..3 {
            p[i] += by[i] * p[3];
        }
    }
    c
}

fn line(a: Vec3, b: Vec3) -> Option<Nc> {
    Nc::from_geo(&Geo::Line { start: a, end: b })
}

fn straight(c: &Nc, tol: f64) -> bool {
    let (a, b) = (c.start(), c.end());
    let d = unit(sub(b, a));
    dist(a, b) > tol && samples(c, 8).all(|p| {
        let v = sub(p, a);
        dist(v, scale(d, dot(v, d))) <= tol
    })
}

/// The normalized parameters of the surface point nearest to `p`, to rounding (the sweep of
/// [`Srf::closest_st`] stops at about a thousandth of a millimetre).
fn closest(s: &Srf, p: Vec3) -> (f64, f64) {
    let (mut a, mut b) = s.closest_st(p);
    for _ in 0..12 {
        let h = 1e-5;
        let slope = |x0: Vec3, x1: Vec3, d: f64| scale(sub(x1, x0), 1.0 / d);
        let (a0, a1, b0, b1) = ((a - h).max(0.0), (a + h).min(1.0), (b - h).max(0.0), (b + h).min(1.0));
        let (u, v) = (slope(s.at_st(a0, b), s.at_st(a1, b), a1 - a0), slope(s.at_st(a, b0), s.at_st(a, b1), b1 - b0));
        let r = sub(p, s.at_st(a, b));
        let (uu, uv, vv, ur, vr) = (dot(u, u), dot(u, v), dot(v, v), dot(u, r), dot(v, r));
        let det = uu * vv - uv * uv;
        if det <= 1e-14 * uu * vv {
            break;
        }
        let next = ((a + (vv * ur - uv * vr) / det).clamp(0.0, 1.0), (b + (uu * vr - uv * ur) / det).clamp(0.0, 1.0));
        if dist(s.at_st(next.0, next.1), p) >= dist(s.at_st(a, b), p) {
            break;
        }
        (a, b) = next;
    }
    (a, b)
}

/// How far a point is from a face; for a flat face its outline counts, so of two faces in one
/// plane the one under the point is found.
fn distance(f: &Face, p: Vec3) -> f64 {
    let Some(s) = Srf::of(&f.surface) else { return f64::MAX };
    let (a, b) = closest(&s, p);
    let q = s.at_st(a, b);
    let Some(n) = f.flat(1e-6).filter(|_| !f.whole) else { return dist(p, q) };
    // The turns the outline makes about the foot of the point.
    let x = unit(cross(n, if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
    let y = cross(n, x);
    let foot = sub(p, scale(n, dot(sub(p, s.points[0]), n)));
    let mut inside = false;
    let mut edge = f64::MAX;
    for l in &f.loops {
        for c in l {
            let pts: Vec<Vec3> = samples(c, if c.degree == 1 && c.points.len() == 2 { 1 } else { 48 }).collect();
            for w in pts.windows(2) {
                let (u, v) = (sub(w[0], foot), sub(w[1], foot));
                let (u, v) = ([dot(u, x), dot(u, y)], [dot(v, x), dot(v, y)]);
                if (u[1] > 0.0) != (v[1] > 0.0) && u[0] - u[1] * (v[0] - u[0]) / (v[1] - u[1]) > 0.0 {
                    inside = !inside;
                }
                let d = sub(w[1], w[0]);
                let t = (dot(sub(p, w[0]), d) / dot(d, d).max(1e-300)).clamp(0.0, 1.0);
                edge = edge.min(dist(p, add(w[0], scale(d, t))));
            }
        }
    }
    if inside { dot(sub(p, s.points[0]), n).abs() } else { edge }
}

/// The face of `brep` nearest to a clicked point.
pub fn face_at(brep: &Geo, click: Vec3) -> Option<usize> {
    let Geo::Brep { faces, .. } = brep else { return None };
    faces
        .iter()
        .enumerate()
        .filter_map(|(i, f)| Some((i, distance(&read(f)?, click))))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// The boundary curves of a face, for a preview at `by` from its place.
pub fn outline(brep: &Geo, face: usize, by: Vec3) -> Vec<Geo> {
    let Geo::Brep { faces, .. } = brep else { return Vec::new() };
    faces.get(face).and_then(read).map(|f| f.curves().map(|c| moved(c, by).to_geo()).collect()).unwrap_or_default()
}

/// The face's normal at a point of it.
pub fn normal(brep: &Geo, face: usize, at: Vec3) -> Option<Vec3> {
    let Geo::Brep { faces, .. } = brep else { return None };
    let f = read(faces.get(face)?)?;
    let s = Srf::of(&f.surface)?;
    let (a, b) = closest(&s, at);
    Some(unit(s.normal_st(a, b)))
}

const BENDS: &str = "a face next to it is not flat or straight up to the edge, so it cannot follow";

/// `brep` with its face number `face` moved by `by`.
pub fn move_face(brep: &Geo, face: usize, by: Vec3, tol: f64) -> Result<Geo, String> {
    let Geo::Brep { faces, solid, .. } = brep else {
        return Err("the object is not a polysurface or a solid".into());
    };
    let mut read: Vec<Face> = faces.iter().map(read).collect::<Option<_>>().ok_or("the object has a face without a surface")?;
    let edge: Vec<Nc> = read.get(face).ok_or("the face is not there")?.curves().cloned().collect();
    let near = |p: Vec3| edge.iter().any(|c| {
        dist(c.start(), p) <= tol || dist(c.end(), p) <= tol || dist(c.eval(c.closest(p)), p) <= tol
    });
    for (i, f) in read.iter_mut().enumerate() {
        if i == face {
            let Geo::Surface { points, .. } = &mut f.surface else { return Err("the face has no surface".into()) };
            for p in points { *p = add(*p, by); }
            for c in f.loops.iter_mut().flatten() { *c = moved(c, by); }
        } else if f.curves().any(|c| near(c.start()) || near(c.end()) || samples(c, 4).all(near)) {
            follow(f, by, tol, &near)?;
        }
    }
    Ok(Geo::Brep { faces: read.into_iter().map(Face::geo).collect(), solid: *solid, display: None })
}

/// Let a neighbour follow the moved edge.
fn follow(f: &mut Face, by: Vec3, tol: f64, near: &dyn Fn(Vec3) -> bool) -> Result<(), String> {
    let on_edge: Vec<Vec<bool>> = f.loops.iter().map(|l| l.iter().map(|c| samples(c, 8).all(near)).collect()).collect();
    let mut loops = Vec::with_capacity(f.loops.len());
    for (l, on) in f.loops.iter().zip(&on_edge) {
        let mut out = Vec::with_capacity(l.len());
        for (c, on) in l.iter().zip(on) {
            let ends = [c.start(), c.end()].map(|p| if near(p) { add(p, by) } else { p });
            out.push(if *on {
                moved(c, by)
            } else if ends == [c.start(), c.end()] {
                c.clone()
            } else if straight(c, tol) {
                if dot(sub(ends[1], ends[0]), sub(c.end(), c.start())) <= 0.0 {
                    return Err("the face would pass through the opposite side".into());
                }
                line(ends[0], ends[1]).ok_or(BENDS)?
            } else {
                return Err(BENDS.into());
            });
        }
        loops.push(out);
    }
    f.surface = match f.flat(tol) {
        Some(old) => flat_under(&loops, old, tol).ok_or(BENDS)?,
        None => ruled(f, &on_edge, by, tol).ok_or(BENDS)??,
    };
    if f.whole {
        // A whole surface is given again as one only while its own edges are the boundary.
        let s = Srf::of(&f.surface).ok_or(BENDS)?;
        let corners: Vec<Nc> = crate::pocket::boundary(&s).iter().filter_map(Nc::from_geo).collect();
        f.whole = corners.iter().all(|b| samples(b, 4).all(|p| loops.iter().flatten().any(|c| dist(c.eval(c.closest(p)), p) <= tol)));
    }
    f.loops = loops;
    Ok(())
}

/// The plane through the loops, a little larger than them; `None` when they are not flat.
fn flat_under(loops: &[Vec<Nc>], old: Vec3, tol: f64) -> Option<Geo> {
    let pts: Vec<Vec3> = loops.iter().flatten().flat_map(|c| samples(c, 8)).collect();
    let o = *pts.first()?;
    // The normal of the outer loop's area.
    let ring: Vec<Vec3> = loops.first()?.iter().flat_map(|c| samples(c, 8)).collect();
    let mut n = [0.0; 3];
    for w in ring.windows(2) {
        n = add(n, cross(sub(w[0], o), sub(w[1], o)));
    }
    let mut n = unit(n);
    if dot(n, n) < 0.5 || pts.iter().any(|p| dot(sub(*p, o), n).abs() > tol) {
        return None;
    }
    if dot(n, old) < 0.0 {
        n = scale(n, -1.0);
    }
    let x = unit(cross(n, if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
    let y = cross(n, x);
    let range = |d: Vec3| {
        let (a, b) = pts.iter().map(|p| dot(sub(*p, o), d)).fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
        let m = (b - a) * 0.05 + 1e-3;
        [a - m, b + m]
    };
    let (u, v) = (range(x), range(y));
    let at = |a: f64, b: f64| add(o, add(scale(x, a), scale(y, b)));
    Some(Geo::Surface {
        degree: [1, 1],
        size: [2, 2],
        points: vec![at(u[0], v[0]), at(u[0], v[1]), at(u[1], v[0]), at(u[1], v[1])],
        weights: Vec::new(),
        knots: [vec![u[0], u[0], u[1], u[1]], vec![v[0], v[0], v[1], v[1]]],
    })
}

/// A surface of straight rulings with the end on the moved edge moved: every ruling keeps its
/// other end. `None` when the surface is not one, or its boundary is not across the rulings.
fn ruled(f: &Face, on_edge: &[Vec<bool>], by: Vec3, tol: f64) -> Option<Result<Geo, String>> {
    let Geo::Surface { degree, size, points, weights, knots } = &f.surface else { return None };
    let s = Srf::of(&f.surface)?;
    let index = |d: usize, along: usize, end: usize| if d == 0 { end * size[1] + along } else { along * size[1] + end };
    'dirs: for d in 0..2 {
        if degree[d] != 1 || size[d] != 2 {
            continue;
        }
        let across = size[1 - d];
        if !weights.is_empty() && (0..across).any(|i| (weights[index(d, i, 0)] - weights[index(d, i, 1)]).abs() > 1e-9 * weights[index(d, i, 0)].abs()) {
            continue;
        }
        let at = |p: Vec3| {
            let (a, b) = closest(&s, p);
            if d == 0 { a } else { b }
        };
        let place = |c: &Nc| {
            let t: Vec<f64> = samples(c, 4).map(at).collect();
            let mid = t[2];
            let long = (0..across).map(|i| dist(points[index(d, i, 0)], points[index(d, i, 1)])).fold(0.0, f64::max);
            t.iter().all(|v| (v - mid).abs() * long <= tol.max(1e-6)).then_some(mid)
        };
        let (mut edge, mut rest): (Option<f64>, Vec<Option<f64>>) = (None, Vec::new());
        for (c, on) in f.loops.iter().flatten().zip(on_edge.iter().flatten()) {
            if *on {
                let Some(t) = place(c) else { continue 'dirs };
                if edge.is_some_and(|e: f64| (e - t).abs() > 1e-6) {
                    continue 'dirs;
                }
                edge = Some(t);
            } else {
                rest.push(place(c));
            }
        }
        let Some(edge) = edge else { continue };
        let parallel = (0..across).all(|i| {
            let r = sub(points[index(d, i, 1)], points[index(d, i, 0)]);
            let v = unit(by);
            dist(r, scale(v, dot(r, v))) <= tol * 1e-3
        });
        let far = if parallel {
            // The surface runs on along its rulings, whatever its other boundary is.
            if edge > 0.5 { 0.0 } else { 1.0 }
        } else {
            // Rulings (the seam) are not across; everything else must end at one place.
            let mut ends = f.loops.iter().flatten().zip(on_edge.iter().flatten()).filter(|(_, on)| !**on)
                .zip(&rest).filter(|((c, _), t)| t.is_some() || !straight(c, tol)).map(|(_, t)| *t);
            let first = ends.next()??;
            if ends.any(|t| t.is_none_or(|t| (t - first).abs() > 1e-6)) || (first - edge).abs() < 1e-6 {
                continue;
            }
            first
        };
        let mut out = points.clone();
        for i in 0..across {
            for end in 0..2 {
                let k = index(d, i, end);
                out[k] = add(points[k], scale(by, (end as f64 - far) / (edge - far)));
            }
            let (a, b) = (index(d, i, 0), index(d, i, 1));
            if dot(sub(out[b], out[a]), sub(points[b], points[a])) <= 0.0 && dist(points[a], points[b]) > tol {
                return Some(Err("the face would pass through the opposite side".into()));
            }
        }
        return Some(Ok(Geo::Surface { degree: *degree, size: *size, points: out, weights: weights.clone(), knots: knots.clone() }));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed() -> Geo {
        let q = |a: Vec3, b: Vec3, c: Vec3, d: Vec3| Geo::Surface {
            degree: [1, 1], size: [2, 2], points: vec![a, d, b, c], weights: Vec::new(),
            knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
        };
        let p = |x: f64, y: f64, z: f64| [x, y, z];
        Geo::Brep { solid: true, display: None, faces: vec![
            q(p(0., 0., 0.), p(4., 0., 0.), p(4., 6., 0.), p(0., 6., 0.)),
            q(p(0., 0., 8.), p(0., 6., 8.), p(4., 6., 8.), p(4., 0., 8.)),
            q(p(0., 0., 0.), p(0., 0., 8.), p(4., 0., 8.), p(4., 0., 0.)),
            q(p(0., 6., 0.), p(4., 6., 0.), p(4., 6., 8.), p(0., 6., 8.)),
            q(p(0., 0., 0.), p(0., 6., 0.), p(0., 6., 8.), p(0., 0., 8.)),
            q(p(4., 0., 0.), p(4., 0., 8.), p(4., 6., 8.), p(4., 6., 0.)),
        ] }
    }

    /// Every boundary curve of the body is shared by two faces: nothing opens.
    fn closed(g: &Geo) {
        let Geo::Brep { faces, .. } = g else { panic!() };
        let faces: Vec<Face> = faces.iter().map(|f| read(f).unwrap()).collect();
        for (i, f) in faces.iter().enumerate() {
            for c in f.curves() {
                let s = Srf::of(&f.surface).unwrap();
                assert!(samples(c, 6).all(|p| { let (a, b) = closest(&s, p); dist(s.at_st(a, b), p) < 1e-6 }), "face {i}: curve off its surface");
                assert!(faces.iter().enumerate().any(|(j, g)| j != i && g.curves().any(|o| samples(c, 6).all(|p| dist(o.eval(o.closest(p)), p) < 1e-6))), "face {i}: open edge");
            }
        }
    }

    #[test]
    fn the_top_of_a_box_moves_any_way_and_its_walls_follow() {
        let b = boxed();
        let top = face_at(&b, [2.0, 3.0, 8.0]).unwrap();
        assert_eq!(top, 1);
        for by in [[0.0, 0.0, 3.0], [0.0, 0.0, -5.0], [1.0, 2.0, 0.5]] {
            let r = move_face(&b, top, by, 1e-3).unwrap();
            closed(&r);
            let Geo::Brep { faces, .. } = &r else { panic!() };
            let s = read(&faces[1]).unwrap();
            assert!(Srf::of(&s.surface).unwrap().points.iter().any(|p| dist(*p, add([4.0, 6.0, 8.0], by)) < 1e-9));
        }
        assert!(move_face(&b, top, [0.0, 0.0, -9.0], 1e-3).is_err(), "through the bottom");
    }
}

// ---- Solid Points On ---------------------------------------------------------------------------

/// `brep` as faces: a polysurface, a solid, or one (trimmed) surface.
fn faces_of(brep: &Geo) -> Option<(Vec<Geo>, bool)> {
    match brep {
        Geo::Brep { faces, solid, .. } => Some((faces.clone(), *solid)),
        Geo::Trimmed { .. } | Geo::Surface { .. } => Some((vec![brep.clone()], false)),
        _ => None,
    }
}

/// The points at the ends of the edges, each once.
pub fn corners(brep: &Geo, tol: f64) -> Vec<Vec3> {
    let mut out: Vec<Vec3> = Vec::new();
    for f in faces_of(brep).map(|(f, _)| f).unwrap_or_default().iter().filter_map(read) {
        for c in f.curves() {
            for p in [c.start(), c.end()] {
                if out.iter().all(|q| dist(*q, p) > tol) { out.push(p); }
            }
        }
    }
    out
}

/// The surface through four corners, straight from side to side.
fn bilinear(p: [Vec3; 4], old: Vec3) -> Geo {
    let turn = add(cross(sub(p[1], p[0]), sub(p[3], p[0])), cross(sub(p[3], p[2]), sub(p[1], p[2])));
    let p = if dot(turn, old) < 0.0 { [p[0], p[3], p[2], p[1]] } else { p };
    Geo::Surface {
        degree: [1, 1],
        size: [2, 2],
        points: vec![p[0], p[3], p[1], p[2]],
        weights: Vec::new(),
        knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
    }
}

/// Rhino's Solid Points On: the corner at `from` goes to `to` and the faces that meet there
/// follow, exact and still joined. A flat face stays flat when it can; a face with four
/// corners becomes the ruled surface through them; one with more folds along a straight line.
pub fn move_corner(brep: &Geo, from: Vec3, to: Vec3, tol: f64) -> Result<Geo, String> {
    let (faces, solid) = faces_of(brep).ok_or("the object is not a polysurface or a solid")?;
    let mut out = Vec::with_capacity(faces.len() + 2);
    for geo in &faces {
        let mut f = read(geo).ok_or("the object has a face without a surface")?;
        let at = |p: Vec3| dist(p, from) <= tol;
        if !f.curves().any(|c| at(c.start()) || at(c.end())) {
            out.push(geo.clone());
            continue;
        }
        let Some(s) = Srf::of(&f.surface) else { return Err("the object has a face without a surface".into()) };
        let old = f.flat(tol).unwrap_or_else(|| unit(s.normal_st(0.5, 0.5)));
        let was_flat = f.flat(tol).is_some();
        let before: Vec<Vec3> = f.loops[0].iter().map(Nc::start).collect();
        for c in f.loops.iter_mut().flatten() {
            let ends = [c.start(), c.end()].map(|p| if at(p) { to } else { p });
            if ends == [c.start(), c.end()] { continue; }
            if !straight(c, tol) { return Err("this point ends a curved edge, so its faces cannot follow exactly".into()); }
            *c = line(ends[0], ends[1]).ok_or("the edge would have no length")?;
        }
        if f.loops.iter().flatten().any(|c| !straight(c, tol)) && !was_flat { return Err(BENDS.into()); }
        if let Some(plane) = was_flat.then(|| flat_under(&f.loops, old, tol)).flatten() {
            f.surface = plane;
            f.whole = false;
            out.push(f.geo());
            continue;
        }
        let ring: Vec<Vec3> = f.loops[0].iter().map(Nc::start).collect();
        let n = ring.len();
        if n == 4 && f.loops.len() == 1 && f.loops[0].iter().all(|c| straight(c, tol)) {
            out.push(bilinear([ring[0], ring[1], ring[2], ring[3]], old));
            continue;
        }
        if !was_flat { return Err(BENDS.into()); }
        if let Some(plane) = (n == 3 && f.loops.len() == 1).then(|| flat_under(&f.loops, old, tol)).flatten() {
            f.surface = plane;
            f.whole = false;
            out.push(f.geo());
            continue;
        }
        // The face folds: a triangle at the moved corner, the rest stays in its plane. At a
        // corner that points inward the triangles run from it to every other side.
        let k = before.iter().position(|p| at(*p)).ok_or("a hole of a face cannot follow")?;
        let (a, b) = (before[(k + n - 1) % n], before[(k + 1) % n]);
        let mut area = [0.0; 3];
        for i in 1..n - 1 { area = add(area, cross(sub(before[i], before[0]), sub(before[i + 1], before[0]))); }
        let outward = dot(cross(sub(before[k], a), sub(b, before[k])), area) > 0.0;
        let inside = |t: [Vec3; 3], p: Vec3| (0..3).all(|i| dot(cross(sub(t[(i + 1) % 3], t[i]), sub(p, t[i])), area) > 0.0);
        let ear = [a, before[k], b];
        let blocked = f.loops.iter().flatten().flat_map(|c| samples(c, 8)).any(|p| dist(p, to) > tol && inside(ear, p));
        let mut piece = |curves: Vec<Nc>, holes: &[Vec<Nc>]| -> Result<(), String> {
            let mut loops = vec![curves];
            loops.extend_from_slice(holes);
            let surface = flat_under(&loops, old, tol).ok_or(BENDS)?;
            out.push(Face { surface, loops, whole: false }.geo());
            Ok(())
        };
        let side = |p: Vec3, q: Vec3| line(p, q).ok_or("the face would fold onto itself");
        if outward && !blocked {
            let ring_curves = &f.loops[0];
            piece(vec![ring_curves[(k + n - 1) % n].clone(), ring_curves[k].clone(), side(b, a)?], &[])?;
            let mut rest: Vec<Nc> = (1..n - 1).map(|i| ring_curves[(k + i) % n].clone()).collect();
            rest.push(side(a, b)?);
            piece(rest, &f.loops[1..])?;
        } else if f.loops.len() == 1 && f.loops[0].iter().all(|c| straight(c, tol)) {
            for i in 1..n - 1 {
                let (p, q) = (ring[(k + i) % n], ring[(k + i + 1) % n]);
                piece(vec![side(to, p)?, side(p, q)?, side(q, to)?], &[])?;
            }
        } else {
            return Err("a hole of a face is in the way of the fold".into());
        }
    }
    Ok(Geo::Brep { faces: out, solid, display: None })
}

#[cfg(test)]
mod corner_tests {
    use super::*;

    #[test]
    fn a_box_corner_moves_and_the_solid_stays_exact() {
        let p = |i: usize| [[0.0, 10.0][i & 1], [0.0, 8.0][i >> 1 & 1], [0.0, 6.0][i >> 2]];
        let faces = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]].map(|c| {
            let c = c.map(p);
            bilinear(c, cross(sub(c[1], c[0]), sub(c[3], c[0])))
        });
        let b = Geo::Brep { faces: faces.to_vec(), solid: true, display: None };
        assert_eq!(corners(&b, 1e-6).len(), 8);
        let m = move_corner(&b, [10.0, 8.0, 6.0], [12.0, 9.0, 7.0], 1e-6).unwrap();
        let Geo::Brep { faces, solid, .. } = &m else { panic!() };
        assert!(*solid);
        assert_eq!(faces.len(), 6);
        assert!(corners(&m, 1e-6).iter().any(|p| dist(*p, [12.0, 9.0, 7.0]) < 1e-9));
        assert_eq!(corners(&m, 1e-6).len(), 8);
        // Moved along an edge the faces that stay flat stay planes.
        let m = move_corner(&b, [10.0, 8.0, 6.0], [10.0, 8.0, 9.0], 1e-6).unwrap();
        let Geo::Brep { faces, .. } = &m else { panic!() };
        assert_eq!(faces.iter().filter(|f| read(f).unwrap().flat(1e-6).is_some()).count(), 5);
    }
}
