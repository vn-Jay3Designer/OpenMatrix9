// SPDX-License-Identifier: LGPL-2.1-or-later
//! The holes of an exact body (Rhino's MoveHole, ArrayHole, ArrayHolePolar): a hole is an
//! inner edge loop of a flat face and the faces that lead from it into the body, to a bottom or
//! out through another face. It comes apart into the body with the hole filled and the exact
//! solid that fills it.
use crate::exact::Nc;
use crate::nurbs::Srf;
use om9_addon_abi::session::{Geo, Vec3, apply, dist, dot, sub, unit};

pub struct Hole {
    /// The body without the hole.
    pub filled: Geo,
    /// What fills the hole: one closed solid.
    pub plug: Geo,
    /// Normal of the flat face the hole was picked on (either way).
    pub normal: Vec3,
    /// The picked edge loop, as points round it.
    pub outline: Vec<Vec3>,
}

struct Face {
    geo: Geo,
    loops: Vec<Vec<Nc>>,
    /// Which loop is the outer edge.
    outer: usize,
    flat: Option<Vec3>,
}

fn sample(c: &Nc, n: usize) -> Vec<Vec3> {
    (0..=n).map(|i| c.eval(i as f64 / n as f64)).collect()
}

fn read(face: &Geo, tol: f64) -> Option<Face> {
    let (surface, loops) = match face {
        Geo::Surface { .. } => (face, vec![crate::pocket::boundary(&Srf::of(face)?)]),
        Geo::Trimmed { surface, loops, .. } => (&**surface, loops.clone()),
        _ => return None,
    };
    let loops: Vec<Vec<Nc>> = loops.iter().map(|l| l.iter().map(Nc::from_geo).collect::<Option<Vec<_>>>()).collect::<Option<_>>()?;
    let s = Srf::of(surface)?;
    let n = unit(s.normal_st(0.5, 0.5));
    let flat = (dot(n, n) > 0.5 && s.points.iter().all(|p| dot(sub(*p, s.points[0]), n).abs() <= tol)).then_some(n);
    // The outer edge spans the most.
    let span = |l: &Vec<Nc>| {
        let pts: Vec<Vec3> = l.iter().flat_map(|c| sample(c, 16)).collect();
        (0..3).map(|i| {
            let (lo, hi) = pts.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p[i]), hi.max(p[i])));
            (hi - lo).powi(2)
        }).sum::<f64>()
    };
    let outer = (0..loops.len()).max_by(|a, b| span(&loops[*a]).total_cmp(&span(&loops[*b])))?;
    Some(Face { geo: face.clone(), loops, outer, flat })
}

/// The same edge, seen from two faces.
fn same(a: &Nc, b: &Nc, tol: f64) -> bool {
    let ends = |c: &Nc| (c.start(), c.end());
    let ((a0, a1), (b0, b1)) = (ends(a), ends(b));
    let meet = (dist(a0, b0) <= tol && dist(a1, b1) <= tol) || (dist(a0, b1) <= tol && dist(a1, b0) <= tol);
    meet && [0.21, 0.5, 0.83].iter().all(|t| {
        let p = a.eval(*t);
        dist(p, b.eval(b.closest(p))) <= tol
    })
}

fn trimmed(face: &Geo, loops: Vec<&Vec<Nc>>) -> Geo {
    let surface = match face {
        Geo::Trimmed { surface, .. } => surface.clone(),
        whole => Box::new(whole.clone()),
    };
    Geo::Trimmed { surface, loops: loops.iter().map(|l| l.iter().map(Nc::to_geo).collect()).collect(), display: None }
}

/// The hole whose edge is nearest to a click, within `reach`.
pub fn hole_at(brep: &Geo, click: Vec3, reach: f64, tol: f64) -> Option<Hole> {
    let Geo::Brep { faces, .. } = brep else { return None };
    let faces: Vec<Face> = faces.iter().map(|f| read(f, tol)).collect::<Option<_>>()?;
    let mut near: Vec<(f64, usize, usize)> = Vec::new();
    for (i, f) in faces.iter().enumerate().filter(|(_, f)| f.flat.is_some()) {
        for j in (0..f.loops.len()).filter(|j| *j != f.outer) {
            let d = f.loops[j].iter().map(|c| dist(click, c.eval(c.closest(click)))).fold(f64::MAX, f64::min);
            near.push((d, i, j));
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.iter().take_while(|n| n.0 <= reach).find_map(|&(_, i, j)| taken_out(&faces, i, j, tol))
}

/// Follow the walls from loop `j` of face `i`.
fn taken_out(faces: &[Face], i: usize, j: usize, tol: f64) -> Option<Hole> {
    let mut mouths = vec![(i, j)];
    let mut walls: Vec<usize> = Vec::new();
    // Every (face, loop) an edge belongs to, other than the face asking.
    let across = |from: usize, edge: &Nc| -> Option<(usize, usize)> {
        faces.iter().enumerate().filter(|(k, _)| *k != from).find_map(|(k, f)| {
            f.loops.iter().position(|l| l.iter().any(|c| same(c, edge, tol))).map(|l| (k, l))
        })
    };
    let mut open: Vec<(usize, &Nc)> = faces[i].loops[j].iter().map(|c| (i, c)).collect();
    while let Some((from, edge)) = open.pop() {
        let Some((face, ring)) = across(from, edge) else {
            // The seam of a round wall has the same face on both sides; anything else is a gap.
            let seam = faces[from].loops.iter().flatten().filter(|c| same(c, edge, tol)).count() > 1;
            if seam && walls.contains(&from) { continue; }
            return None;
        };
        if walls.contains(&face) || mouths.contains(&(face, ring)) {
            continue;
        }
        if faces[face].flat.is_some() && ring != faces[face].outer {
            // Out through another face.
            mouths.push((face, ring));
            open.extend(faces[face].loops[ring].iter().map(|c| (face, c)));
            continue;
        }
        if mouths.iter().any(|m| m.0 == face) {
            return None;
        }
        walls.push(face);
        open.extend(faces[face].loops.iter().flatten().map(|c| (face, c)));
    }
    if walls.is_empty() || mouths.iter().any(|m| walls.contains(&m.0)) {
        return None;
    }
    let mut filled = Vec::new();
    for (k, f) in faces.iter().enumerate().filter(|(k, _)| !walls.contains(k)) {
        if !mouths.iter().any(|m| m.0 == k) {
            filled.push(f.geo.clone());
            continue;
        }
        let mut keep = vec![&f.loops[f.outer]];
        keep.extend((0..f.loops.len()).filter(|l| *l != f.outer && !mouths.contains(&(k, *l))).map(|l| &f.loops[l]));
        filled.push(trimmed(&f.geo, keep));
    }
    let mut plug: Vec<Geo> = walls.iter().map(|k| faces[*k].geo.clone()).collect();
    plug.extend(mouths.iter().map(|(k, l)| trimmed(&faces[*k].geo, vec![&faces[*k].loops[*l]])));
    Some(Hole {
        filled: Geo::Brep { faces: filled, solid: true, display: None },
        plug: Geo::Brep { faces: plug, solid: true, display: None },
        normal: faces[i].flat?,
        outline: faces[i].loops[j].iter().flat_map(|c| sample(c, 32)).collect(),
    })
}

/// An exact body under a rigid motion.
pub fn placed(g: &Geo, m: &[f64; 16]) -> Geo {
    let all = |points: &[Vec3]| points.iter().map(|p| apply(m, *p)).collect::<Vec<_>>();
    let turned = |v: Vec3| sub(apply(m, v), apply(m, [0.0; 3]));
    match g {
        Geo::Line { start, end } => Geo::Line { start: apply(m, *start), end: apply(m, *end) },
        Geo::Polyline { points, closed } => Geo::Polyline { points: all(points), closed: *closed },
        Geo::Circle { center, x, y, radius } => Geo::Circle { center: apply(m, *center), x: turned(*x), y: turned(*y), radius: *radius },
        Geo::Arc { center, x, y, radius, angle } => {
            Geo::Arc { center: apply(m, *center), x: turned(*x), y: turned(*y), radius: *radius, angle: *angle }
        }
        Geo::Nurbs { degree, points, weights, knots } => {
            Geo::Nurbs { degree: *degree, points: all(points), weights: weights.clone(), knots: knots.clone() }
        }
        Geo::Surface { degree, size, points, weights, knots } => {
            Geo::Surface { degree: *degree, size: *size, points: all(points), weights: weights.clone(), knots: knots.clone() }
        }
        Geo::Trimmed { surface, loops, .. } => Geo::Trimmed {
            surface: Box::new(placed(surface, m)),
            loops: loops.iter().map(|l| l.iter().map(|c| placed(c, m)).collect()).collect(),
            display: None,
        },
        Geo::Brep { faces, solid, .. } => Geo::Brep { faces: faces.iter().map(|f| placed(f, m)).collect(), solid: *solid, display: None },
        other => other.clone(),
    }
}
