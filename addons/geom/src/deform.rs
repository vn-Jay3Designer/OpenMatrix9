// SPDX-License-Identifier: LGPL-2.1-or-later
//! Exact deformations (Bend, Twist, Taper, Flow …) of curves, surfaces, trimmed surfaces and
//! polysurfaces, like Rhino 5: the result stays a smooth NURBS within a tolerance of the
//! deformed shape. Moving only the control points is kept when it is already within the
//! tolerance (an affine map, or a dense surface): that keeps the structure and the weight.
//! Otherwise the deformed shape is fitted again, with only as many points as it needs.
use crate::nurbs::Srf;
use om9_addon_abi::session::{Geo, Vec3, dist};

/// Deformations of B-Rep faces fit a little tighter so that neighbouring faces still sew.
pub const FACE_TOL: f64 = 0.0004;
pub const TOL: f64 = 0.001;

fn curve_closed(g: &Geo) -> bool {
    match g {
        Geo::Circle { .. } => true,
        Geo::Polyline { closed, .. } => *closed,
        Geo::Nurbs { points, .. } => points.len() > 2 && dist(points[0], *points.last().unwrap()) < 1e-9,
        _ => false,
    }
}

/// Moving the control points of a curve (a polyline keeps its corners: each span refined).
fn curve_by_points(g: &Geo, f: &dyn Fn(Vec3) -> Vec3) -> Option<Geo> {
    match g {
        Geo::Nurbs { degree, points, weights, knots } if *degree > 1 => Some(Geo::Nurbs {
            degree: *degree,
            points: points.iter().map(|&p| f(p)).collect(),
            weights: weights.clone(),
            knots: knots.clone(),
        }),
        _ => None,
    }
}

fn curve_error(a: &dyn Fn(f64) -> Option<Vec3>, b: &Geo, n: usize) -> f64 {
    let mut worst = 0.0f64;
    for i in 0..n {
        let t = (i as f64 + 0.5) / n as f64;
        match (a(t), crate::eval_geo(b, t)) {
            (Some(p), Some(q)) => worst = worst.max(dist(p, q)),
            _ => return f64::INFINITY,
        }
    }
    worst
}

/// A curve deformed by `f`, within `tol`.
pub fn curve(g: &Geo, f: &dyn Fn(Vec3) -> Vec3, tol: f64) -> Option<Geo> {
    let target = |t: f64| crate::eval_geo(g, t).map(f);
    if let Geo::Line { start, end } = g {
        let (a, b) = (f(*start), f(*end));
        let straight = (1..4).all(|i| {
            let t = i as f64 / 4.0;
            target(t).is_some_and(|p| dist(p, om9_addon_abi::session::add(a, om9_addon_abi::session::scale(om9_addon_abi::session::sub(b, a), t))) <= tol * 0.01)
        });
        if straight {
            return Some(Geo::Line { start: a, end: b });
        }
    }
    // Polylines keep their corners: each straight span is fitted on its own and the pieces
    // join with a kink (Rhino bends a polyline into a smooth curve per segment).
    let corners: Option<Vec<Vec3>> = match g {
        Geo::Polyline { points, closed } if points.len() > 2 => {
            let mut p = points.clone();
            if *closed {
                p.push(points[0]);
            }
            Some(p)
        }
        Geo::Nurbs { degree: 1, points, .. } if points.len() > 2 => Some(points.clone()),
        _ => None,
    };
    if let Some(c) = corners {
        let pieces: Option<Vec<Geo>> = c
            .windows(2)
            .filter(|w| dist(w[0], w[1]) > 1e-12)
            .map(|w| curve(&Geo::Line { start: w[0], end: w[1] }, f, tol))
            .collect();
        return join_cubic(&pieces?);
    }    if let Some(moved) = curve_by_points(g, f)
        && curve_error(&target, &moved, 64) <= tol
    {
        return Some(moved);
    }
    let closed = curve_closed(g);
    let mut n = 16usize;
    loop {
        let count = if closed { n } else { n + 1 };
        let pts: Option<Vec<Vec3>> = (0..count).map(|i| target(i as f64 / n as f64)).collect();
        let geo = crate::interpolate(&pts?, 3, closed)?;
        // The fitted curve's own parameter is not the source's: compare by closest samples
        // of a dense polyline of the fit.
        let dense: Vec<Vec3> = (0..=8 * n).filter_map(|i| crate::eval_geo(&geo, i as f64 / (8 * n) as f64)).collect();
        let mut worst = 0.0f64;
        for i in 0..2 * n {
            let p = target((i as f64 + 0.5) / (2 * n) as f64)?;
            let d = dense
                .windows(2)
                .map(|w| seg_dist(p, w[0], w[1]))
                .fold(f64::INFINITY, f64::min);
            worst = worst.max(d);
        }
        if worst <= tol || n >= 1024 {
            return Some(geo);
        }
        n *= 2;
    }
}

/// Clamped cubic pieces end to end as one curve with a kink at each joint.
fn join_cubic(pieces: &[Geo]) -> Option<Geo> {
    let mut points: Vec<Vec3> = Vec::new();
    let mut knots = vec![0.0; 4];
    for (i, g) in pieces.iter().enumerate() {
        let Geo::Nurbs { degree: 3, points: p, knots: k, weights } = g else { return None };
        if !weights.is_empty() {
            return None;
        }
        let n = p.len();
        let (a, b) = (k[3], k[n]);
        for x in &k[4..n] {
            knots.push(i as f64 + (x - a) / (b - a));
        }
        let end = (i + 1) as f64;
        knots.extend_from_slice(&[end; 3]);
        if i == 0 {
            points.extend_from_slice(p);
        } else {
            points.extend_from_slice(&p[1..]);
        }
    }
    knots.push(pieces.len() as f64);
    let last = *knots.last()?;
    let knots = knots.into_iter().map(|x| x / last).collect();
    Some(Geo::Nurbs { degree: 3, points, weights: Vec::new(), knots })
}

fn seg_dist(p: Vec3, a: Vec3, b: Vec3) -> f64 {
    use om9_addon_abi::session::{add, dot, scale, sub};
    let ab = sub(b, a);
    let l2 = dot(ab, ab);
    let t = if l2 > 0.0 { (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
    dist(p, add(a, scale(ab, t)))
}

/// An untrimmed NURBS surface deformed by `f`, within `tol`.
pub fn surface(g: &Geo, f: &dyn Fn(Vec3) -> Vec3, tol: f64) -> Option<Geo> {
    let s = Srf::of(g)?;
    let off = |a: f64, b: f64| f(s.at_st(a, b));
    if let Geo::Surface { degree, size, points, weights, knots } = g {
        let moved = Geo::Surface {
            degree: *degree,
            size: *size,
            points: points.iter().map(|&p| f(p)).collect(),
            weights: weights.clone(),
            knots: knots.clone(),
        };
        let m = Srf::of(&moved)?;
        let k = 24;
        let mut worst = 0.0f64;
        for i in 0..=k {
            for j in 0..=k {
                let (a, b) = (i as f64 / k as f64, j as f64 / k as f64);
                worst = worst.max(dist(m.at_st(a, b), off(a, b)));
            }
        }
        if worst <= tol {
            return Some(moved);
        }
    }
    crate::offset::fit_grid(&off, tol).ok().map(|o| o.geo)
}

/// Any exact object deformed by `f`: curves, surfaces, trimmed surfaces and B-Reps (each face
/// and its trims), within `tol`. `None` for what has no exact form here.
pub fn geo(g: &Geo, f: &dyn Fn(Vec3) -> Vec3, tol: f64) -> Option<Geo> {
    match g {
        Geo::Line { .. } | Geo::Polyline { .. } | Geo::Circle { .. } | Geo::Arc { .. } | Geo::Nurbs { .. } => curve(g, f, tol),
        Geo::Surface { .. } => surface(g, f, tol),
        Geo::Trimmed { surface: srf, loops, .. } => {
            let srf = surface(srf, f, tol)?;
            let loops: Option<Vec<Vec<Geo>>> = loops
                .iter()
                .map(|l| l.iter().map(|c| curve(c, f, tol)).collect())
                .collect();
            Some(Geo::Trimmed { surface: Box::new(srf), loops: loops?, display: None })
        }
        Geo::Brep { faces, solid, .. } => {
            if faces.is_empty() {
                return None;
            }
            let faces: Option<Vec<Geo>> = faces.iter().map(|x| geo(x, f, tol.min(FACE_TOL))).collect();
            Some(Geo::Brep { faces: faces?, solid: *solid, display: None })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use om9_addon_abi::session::{add, norm, sub};

    fn bend(p: Vec3) -> Vec3 {
        // Wrap the x axis round a circle of radius 10 about (0, 10, 0) (y up).
        let r = 10.0;
        let phi = p[0] / r;
        let h = r - p[1];
        [h * phi.sin(), r - h * phi.cos(), p[2]]
    }

    #[test]
    fn bent_flat_surface_follows_the_arc() {
        // A 2 × 2 plane from x 0..20, z 0..4: moving its four points would keep it flat.
        let plane = Geo::Surface {
            degree: [1, 1],
            size: [2, 2],
            points: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 4.0], [20.0, 0.0, 0.0], [20.0, 0.0, 4.0]],
            weights: Vec::new(),
            knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
        };
        let g = surface(&plane, &bend, TOL).unwrap();
        let s = Srf::of(&g).unwrap();
        for i in 0..=20 {
            for j in 0..=4 {
                let p = s.at_st(i as f64 / 20.0, j as f64 / 4.0);
                let r = norm(sub([p[0], p[1], 0.0], [0.0, 10.0, 0.0]));
                assert!((r - 10.0).abs() < 2e-3, "on the radius 10 arc: {r}");
            }
        }
        let Geo::Surface { size, .. } = g else { panic!() };
        assert!(size[0] * size[1] <= 40 * 12, "light: {size:?}");
    }

    #[test]
    fn affine_map_keeps_the_surface_structure() {
        let plane = Geo::Surface {
            degree: [1, 1],
            size: [2, 2],
            points: vec![[0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]],
            weights: Vec::new(),
            knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
        };
        let g = surface(&plane, &|p| add(p, [p[0], 0.0, 0.0]), TOL).unwrap();
        let Geo::Surface { size, .. } = g else { panic!() };
        assert_eq!(size, [2, 2]);
    }

    #[test]
    fn bent_line_is_a_smooth_arc_within_tolerance() {
        let g = curve(&Geo::Line { start: [0.0; 3], end: [20.0, 0.0, 0.0] }, &bend, TOL).unwrap();
        for i in 0..=200 {
            let p = crate::eval_geo(&g, i as f64 / 200.0).unwrap();
            let r = norm(sub(p, [0.0, 10.0, 0.0]));
            assert!((r - 10.0).abs() < 1.5e-3, "{r}");
        }
    }
}
