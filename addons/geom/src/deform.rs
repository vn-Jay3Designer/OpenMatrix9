// SPDX-License-Identifier: LGPL-2.1-or-later
//! Exact deformations (Bend, Twist, Taper, Flow …) of curves, surfaces, trimmed surfaces and
//! polysurfaces, like Rhino 5: the result stays a smooth NURBS within a tolerance of the
//! deformed shape. Moving only the control points is kept when it is already within the
//! tolerance (an affine map, or a dense surface): that keeps the structure and the weight.
//! Otherwise the deformed shape is fitted again, with only as many points as it needs.
use crate::nurbs::Srf;
use om9_addon_abi::session::{Geo, Vec3, add, dist, dot, norm, scale, sub};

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

/// Where a path that is otherwise straight bends (0 to 1), none when it is straight or curved.
fn bends(path: &dyn Fn(f64) -> Vec3) -> Vec<f64> {
    const N: usize = 64;
    let p: Vec<Vec3> = (0..=N).map(|i| path(i as f64 / N as f64)).collect();
    let long: f64 = p.windows(2).map(|w| dist(w[0], w[1])).sum();
    let turn = |i: usize| norm(add(sub(p[i - 1], scale(p[i], 2.0)), p[i + 1])) > 1e-9 * long.max(1e-3);
    let mut out = Vec::new();
    let mut i = 1;
    while i < N {
        if !turn(i) { i += 1; continue; }
        if i + 1 < N && turn(i + 1) {
            // Between two samples: where the straight parts before and after meet.
            if i + 2 < N && turn(i + 2) { return Vec::new(); }
            let (l, r) = (sub(p[i], p[i - 1]), sub(p[i + 2], p[i + 1]));
            let d = sub(l, r);
            let x = dot(sub(sub(p[i + 1], p[i]), r), d) / dot(d, d);
            if !(0.0..=1.0).contains(&x) { return Vec::new(); }
            out.push((i as f64 + x) / N as f64);
            i += 2;
        } else {
            out.push(i as f64 / N as f64);
        }
        i += 1;
    }
    out
}

/// A surface straight in one or both directions, whose straight lines bend at a few places: cut
/// there, its control points moved. `None` when that is not within `tol` of the deformation.
fn surface_with_bends(g: &Geo, s: &Srf, f: &dyn Fn(Vec3) -> Vec3, tol: f64) -> Option<Geo> {
    let Geo::Surface { degree, size, points, weights, knots } = g else { return None };
    let (mut size, mut knots) = (*size, knots.clone());
    let w = |i: usize| weights.get(i).copied().unwrap_or(1.0);
    let mut poles: Vec<[f64; 4]> = points.iter().enumerate().map(|(i, p)| [p[0] * w(i), p[1] * w(i), p[2] * w(i), w(i)]).collect();
    let mut cut = false;
    for dir in 0..2 {
        if degree[dir] != 1 || size[dir] != 2 { continue; }
        let at = bends(&|t| f(if dir == 0 { s.at_st(t, 0.37) } else { s.at_st(0.37, t) }));
        if at.is_empty() { continue; }
        cut = true;
        let steps: Vec<f64> = std::iter::once(0.0).chain(at).chain(std::iter::once(1.0)).collect();
        let (nu, nv) = (size[0], size[1]);
        let mix = |a: [f64; 4], b: [f64; 4], t: f64| std::array::from_fn(|k| a[k] * (1.0 - t) + b[k] * t);
        poles = if dir == 0 {
            steps.iter().flat_map(|&t| (0..nv).map(|j| mix(poles[j], poles[nv + j], t)).collect::<Vec<_>>()).collect()
        } else {
            (0..nu).flat_map(|i| steps.iter().map(|&t| mix(poles[i * 2], poles[i * 2 + 1], t)).collect::<Vec<_>>()).collect()
        };
        let (lo, hi) = (knots[dir][0], *knots[dir].last()?);
        let mut k = vec![lo];
        k.extend(steps.iter().map(|t| lo + (hi - lo) * t));
        k.push(hi);
        knots[dir] = k;
        size[dir] = steps.len();
    }
    if !cut { return None; }
    let bent = Geo::Surface {
        degree: *degree, size, knots,
        points: poles.iter().map(|p| f([p[0] / p[3], p[1] / p[3], p[2] / p[3]])).collect(),
        weights: if weights.is_empty() { Vec::new() } else { poles.iter().map(|p| p[3]).collect() },
    };
    let m = Srf::of(&bent)?;
    let k = 40;
    let near = (0..=k).all(|i| (0..=k).all(|j| {
        let (a, b) = (i as f64 / k as f64, j as f64 / k as f64);
        dist(m.at_st(a, b), f(s.at_st(a, b))) <= tol
    }));
    near.then_some(bent)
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
        // Bent only at a few places (Stretch grows what lies between two points): straight
        // between them.
        let at = |t: f64| add(*start, scale(sub(*end, *start), t));
        let bends = bends(&|t| f(at(t)));
        if !bends.is_empty() {
            let points: Vec<Vec3> = std::iter::once(0.0).chain(bends).chain(std::iter::once(1.0)).map(|t| f(at(t))).collect();
            return Some(Geo::Nurbs { degree: 1, knots: crate::clamped_uniform(points.len(), 1), points, weights: Vec::new() });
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
        let pieces = pieces?;
        // Every span stayed straight (a move, a scale, a taper along it): still a polyline.
        let pieces: Vec<Geo> = pieces.into_iter().flat_map(|g| match g {
            Geo::Nurbs { degree: 1, points, .. } => points.windows(2).map(|w| Geo::Line { start: w[0], end: w[1] }).collect(),
            other => vec![other],
        }).collect();
        if let Some(lines) = pieces.iter().map(|g| match g { Geo::Line { start, end } => Some((*start, *end)), _ => None }).collect::<Option<Vec<_>>>() {
            let mut pts: Vec<Vec3> = lines.iter().map(|l| l.0).collect();
            pts.push(lines.last()?.1);
            let knots = crate::clamped_uniform(pts.len(), 1);
            return Some(Geo::Nurbs { degree: 1, points: pts, weights: Vec::new(), knots });
        }
        // Straight spans among bent ones: each a cubic too, so the pieces join.
        let cubic: Option<Vec<Geo>> = pieces
            .into_iter()
            .map(|g| match g {
                Geo::Line { start, end } => {
                    let at = |t: f64| om9_addon_abi::session::add(start, om9_addon_abi::session::scale(om9_addon_abi::session::sub(end, start), t));
                    Some(Geo::Nurbs { degree: 3, points: vec![start, at(1.0 / 3.0), at(2.0 / 3.0), end], weights: Vec::new(), knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0] })
                }
                other => Some(other),
            })
            .collect();
        return join_cubic(&cubic?);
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
pub fn join_cubic(pieces: &[Geo]) -> Option<Geo> {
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

/// A sampled outline (a section, a merged profile) as a smooth curve: runs between corners
/// (turning more than `corner_deg` at one sample) become cubic pieces, joined with a kink at
/// each corner; with no corner a closed outline is one periodic smooth curve.
pub fn smooth_with_corners(points: &[Vec3], closed: bool, corner_deg: f64) -> Option<Geo> {
    use om9_addon_abi::session::{dot, sub, unit};
    let mut p: Vec<Vec3> = points.to_vec();
    p.dedup_by(|a, b| dist(*a, *b) < 1e-9);
    if closed && p.len() > 2 && dist(p[0], *p.last()?) < 1e-9 {
        p.pop();
    }
    let n = p.len();
    if n < 3 {
        return crate::interpolate(&p, 1, false);
    }
    let cos_lim = corner_deg.to_radians().cos();
    let is_corner = |i: usize| -> bool {
        if !closed && (i == 0 || i == n - 1) {
            return true;
        }
        let a = p[(i + n - 1) % n];
        let b = p[(i + 1) % n];
        let (d0, d1) = (sub(p[i], a), sub(b, p[i]));
        if dist(a, p[i]) < 1e-12 || dist(b, p[i]) < 1e-12 {
            return false;
        }
        dot(unit(d0), unit(d1)) < cos_lim
    };
    let corners: Vec<usize> = (0..n).filter(|&i| is_corner(i)).collect();
    if corners.is_empty() {
        return crate::interpolate(&p, 3, closed);
    }
    // Runs from corner to corner (round the end when closed).
    let mut pieces = Vec::new();
    let runs = if closed { corners.len() } else { corners.len() - 1 };
    for k in 0..runs {
        let (a, b) = (corners[k], corners[(k + 1) % corners.len()]);
        let mut run = Vec::new();
        let mut i = a;
        loop {
            run.push(p[i]);
            if i == b && run.len() > 1 {
                break;
            }
            i = (i + 1) % n;
            if run.len() > n + 1 {
                break;
            }
        }
        if run.len() < 2 {
            continue;
        }
        let piece = if run.len() == 2 {
            // A straight side as a cubic, to join with the curved runs.
            let (s, e) = (run[0], run[1]);
            let l: Vec<Vec3> = (0..=3).map(|t| om9_addon_abi::session::add(s, om9_addon_abi::session::scale(sub(e, s), t as f64 / 3.0))).collect();
            crate::interpolate(&l, 3, false)?
        } else {
            crate::interpolate(&run, 3, false)?
        };
        pieces.push(piece);
    }
    join_cubic(&pieces)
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
        if let Some(bent) = surface_with_bends(g, &s, f, tol) {
            return Some(bent);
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
            let faces = faces?;
            Some(Geo::Brep { faces: if *solid { without_met_faces(faces) } else { faces }, solid: *solid, display: None })
        }
        _ => None,
    }
}

/// The outline of a face as polylines, dense enough to compare two faces.
fn outline(face: &Geo) -> Vec<Vec<Vec3>> {
    const N: usize = 256;
    match face {
        Geo::Trimmed { loops, .. } if !loops.is_empty() => loops.iter().flatten()
            .map(|c| (0..=N).filter_map(|i| crate::eval_geo(c, i as f64 / N as f64)).collect()).collect(),
        Geo::Trimmed { surface, .. } => outline(surface),
        _ => Srf::of(face).map_or_else(Vec::new, |s| {
            let side = |f: &dyn Fn(f64) -> (f64, f64)| (0..=N).map(|i| { let (a, b) = f(i as f64 / N as f64); s.at_st(a, b) }).collect();
            vec![side(&|t| (t, 0.0)), side(&|t| (1.0, t)), side(&|t| (t, 1.0)), side(&|t| (0.0, t))]
        }),
    }
}

/// The faces of a solid whose ends were brought together (a bar bent round into a ring) without
/// the two that now lie on each other inside it. A solid has no such faces to begin with.
fn without_met_faces(faces: Vec<Geo>) -> Vec<Geo> {
    const TOUCH: f64 = 2e-3;
    let edges: Vec<Vec<Vec<Vec3>>> = faces.iter().map(outline).collect();
    let boxed = |e: &[Vec<Vec3>]| e.iter().flatten().fold([[f64::MAX; 3], [f64::MIN; 3]], |mut b, p| {
        for i in 0..3 { b[0][i] = b[0][i].min(p[i]); b[1][i] = b[1][i].max(p[i]); }
        b
    });
    let boxes: Vec<_> = edges.iter().map(|e| boxed(e)).collect();
    let on = |a: &[Vec<Vec3>], b: &[Vec<Vec3>]| a.iter().flatten().step_by(8)
        .all(|&p| b.iter().any(|l| l.windows(2).any(|w| seg_dist(p, w[0], w[1]) <= TOUCH)));
    // Two faces can share their whole outline and still enclose something (a lens): their
    // middles must meet too.
    let middle = |g: &Geo| Srf::of(if let Geo::Trimmed { surface, .. } = g { surface } else { g }).map(|s| s.at_st(0.5, 0.5));
    let met = |i: usize, j: usize| (0..2).all(|k| dist(boxes[i][k], boxes[j][k]) <= 2.0 * TOUCH)
        && on(&edges[i], &edges[j]) && on(&edges[j], &edges[i])
        && middle(&faces[i]).zip(middle(&faces[j])).is_some_and(|(a, _)| {
            let g = &faces[j];
            Srf::of(if let Geo::Trimmed { surface, .. } = g { surface } else { g }).is_some_and(|s| { let (u, v) = s.closest_st(a); dist(s.at_st(u, v), a) <= 2.0 * TOUCH })
        });
    let mut gone = vec![false; faces.len()];
    for i in 0..faces.len() {
        for j in i + 1..faces.len() {
            if !gone[i] && !gone[j] && met(i, j) { gone[i] = true; gone[j] = true; }
        }
    }
    faces.into_iter().zip(gone).filter(|(_, g)| !g).map(|(f, _)| f).collect()
}

/// What is left of an object pressed onto a plane: the walls that became lines are dropped, and of
/// faces that now cover each other (the top and the bottom of a box) one stays. `None` when nothing
/// has any area left.
pub fn pressed_flat(g: Geo) -> Option<Geo> {
    use om9_addon_abi::session::{cross, norm, sub};
    const TOUCH: f64 = 1e-3;
    let Geo::Brep { faces, .. } = g else { return Some(g) };
    let flat = |face: &Geo| {
        let s = Srf::of(if let Geo::Trimmed { surface, .. } = face { surface } else { face })?;
        let k = 16;
        let at = |i: usize, j: usize| s.at_st(i as f64 / k as f64, j as f64 / k as f64);
        let (mut area, mut size) = (0.0, 0.0f64);
        for i in 0..k {
            for j in 0..k {
                let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
                area += (norm(cross(sub(b, a), sub(c, a))) + norm(cross(sub(c, a), sub(d, a)))) / 2.0;
                size = size.max(dist(at(0, 0), c)).max(dist(at(0, 0), a));
            }
        }
        Some(area <= 1e-7 * size * size)
    };
    let mut kept: Vec<(Geo, Vec<Vec<Vec3>>)> = Vec::new();
    for face in faces {
        if flat(&face).unwrap_or(false) {
            continue;
        }
        let edge = outline(&face);
        let on = |a: &[Vec<Vec3>], b: &[Vec<Vec3>]| a.iter().flatten().step_by(8)
            .all(|&p| b.iter().any(|l| l.windows(2).any(|w| seg_dist(p, w[0], w[1]) <= TOUCH)));
        if !kept.iter().any(|(_, other)| on(&edge, other) && on(other, &edge)) {
            kept.push((face, edge));
        }
    }
    (!kept.is_empty()).then(|| Geo::Brep { faces: kept.into_iter().map(|k| k.0).collect(), solid: false, display: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use om9_addon_abi::session::{add, norm, sub};

    #[test]
    fn a_tapered_rectangle_trim_loop_stays_a_polyline() {
        let r = Geo::Nurbs { degree: 1, points: vec![[0., 0., 0.], [10., 0., 0.], [10., 2., 0.], [0., 2., 0.], [0., 0., 0.]], weights: vec![], knots: vec![0., 0., 0.25, 0.5, 0.75, 1., 1.] };
        let taper = |p: Vec3| { let k = 1.0 - 0.05 * p[0]; [p[0], p[1] * k, p[2] * k] };
        let Some(Geo::Nurbs { degree: 1, points, .. }) = curve(&r, &taper, 0.001) else { panic!("polyline") };
        assert_eq!(points.len(), 5);
        assert!((points[2][1] - 1.0).abs() < 1e-12);
    }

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
    #[test]
    fn a_stretched_box_side_is_cut_where_the_stretch_starts_and_ends() {
        let f = |p: Vec3| [p[0] + (p[0] - 2.0).clamp(0.0, 4.0) * 1.5, p[1], p[2]];
        let g = Geo::Surface { degree: [1, 1], size: [2, 2], weights: Vec::new(),
            points: vec![[0.0; 3], [0.0, 4.0, 0.0], [10.0, 0.0, 0.0], [10.0, 4.0, 0.0]],
            knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]] };
        let Some(Geo::Surface { size, points, .. }) = surface(&g, &f, TOL) else { panic!() };
        assert_eq!(size, [4, 2]);
        for (p, x) in points.chunks(2).zip([0.0, 2.0, 12.0, 16.0]) { assert!((p[0][0] - x).abs() < 1e-9, "{points:?}"); }
        let Some(Geo::Nurbs { degree: 1, points, .. }) = curve(&Geo::Line { start: [0.0; 3], end: [10.0, 0.0, 0.0] }, &f, TOL) else { panic!() };
        assert_eq!(points.len(), 4);
        // Bent smoothly: no corners made up.
        assert!(bends(&|t| [t.cos(), t.sin(), 0.0]).is_empty());
    }
}
