// SPDX-License-Identifier: LGPL-2.1-or-later
//! Matrix Surface Pullback / Surface Inset on an exact body: a closed curve on one face of a
//! B-Rep becomes a pocket `depth` deep into the material — the face gets the curve as a hole,
//! a wall runs from the curve down along the surface normal, and a floor (the face offset by
//! the depth) is trimmed by the wall's bottom edge. Every face is NURBS (fitted within the
//! tolerance), so the pocket stays smooth like Rhino, never faceted.
use crate::exact::Nc;
use crate::nurbs::Srf;
use crate::offset::{fit_grid, offset};
use om9_addon_abi::session::{Geo, Vec3, add, dist, dot, scale, sub, unit};

/// The base surface and trim loops of a face.
fn parts(face: &Geo) -> Option<(&Geo, Vec<Vec<Geo>>)> {
    match face {
        Geo::Surface { .. } => Some((face, Vec::new())),
        Geo::Trimmed { surface, loops, .. } => Some((surface, loops.clone())),
        _ => None,
    }
}

/// The natural boundary of an untrimmed surface as one loop, end to end (degenerate edges,
/// such as a pole, left out).
pub(crate) fn boundary(s: &Srf) -> Vec<Geo> {
    let rev = |g: Geo| Nc::from_geo(&g).map_or(g.clone(), |c| c.reversed().to_geo());
    let edges = [
        s.isocurve(1, 0.0),
        s.isocurve(0, 1.0),
        rev(s.isocurve(1, 1.0)),
        rev(s.isocurve(0, 0.0)),
    ];
    edges
        .into_iter()
        .filter(|g| {
            let a = crate::eval_geo(g, 0.0);
            let b = crate::eval_geo(g, 0.5);
            let c = crate::eval_geo(g, 1.0);
            matches!((a, b, c), (Some(a), Some(b), Some(c)) if dist(a, b) + dist(b, c) > 1e-9)
        })
        .collect()
}

/// Resample a closed polyline to `n` points evenly spaced along its length.
fn even(points: &[Vec3], n: usize) -> Vec<Vec3> {
    let mut p = points.to_vec();
    if p.len() > 2 && dist(p[0], *p.last().unwrap()) < 1e-9 {
        p.pop();
    }
    p.push(p[0]);
    let mut acc = vec![0.0];
    for w in p.windows(2) {
        acc.push(acc.last().unwrap() + dist(w[0], w[1]));
    }
    let total = *acc.last().unwrap();
    let mut out = Vec::with_capacity(n);
    let mut j = 0;
    for i in 0..n {
        let l = total * i as f64 / n as f64;
        while j + 1 < acc.len() - 1 && acc[j + 1] < l {
            j += 1;
        }
        let span = (acc[j + 1] - acc[j]).max(1e-15);
        let t = ((l - acc[j]) / span).clamp(0.0, 1.0);
        out.push(add(p[j], scale(om9_addon_abi::session::sub(p[j + 1], p[j]), t)));
    }
    out
}

fn length(p: &[Vec3]) -> f64 {
    p.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// Resample an open polyline to `n` points evenly spaced along it, ends included.
fn even_open(points: &[Vec3], n: usize) -> Vec<Vec3> {
    let mut acc = vec![0.0];
    for w in points.windows(2) {
        acc.push(acc.last().unwrap() + dist(w[0], w[1]));
    }
    let total = *acc.last().unwrap();
    let mut j = 0;
    (0..n)
        .map(|i| {
            let l = total * i as f64 / (n - 1) as f64;
            while j + 2 < acc.len() && acc[j + 1] < l {
                j += 1;
            }
            let span = (acc[j + 1] - acc[j]).max(1e-15);
            let t = ((l - acc[j]) / span).clamp(0.0, 1.0);
            add(points[j], scale(sub(points[j + 1], points[j]), t))
        })
        .collect()
}

/// A closed outline split at its sharp corners (turning more than `corner_deg`) into open
/// runs from corner to corner; with no corner, the whole outline as one closed run.
fn split_at_corners(outline: &[Vec3], corner_deg: f64) -> Vec<(Vec<Vec3>, bool)> {
    let mut p = outline.to_vec();
    p.dedup_by(|a, b| dist(*a, *b) < 1e-9);
    if p.len() > 2 && dist(p[0], *p.last().unwrap()) < 1e-9 {
        p.pop();
    }
    let n = p.len();
    let lim = corner_deg.to_radians().cos();
    let corners: Vec<usize> = (0..n)
        .filter(|&i| {
            let (a, b) = (p[(i + n - 1) % n], p[(i + 1) % n]);
            dot(unit(sub(p[i], a)), unit(sub(b, p[i]))) < lim
        })
        .collect();
    if corners.is_empty() {
        return vec![(p, true)];
    }
    let k = corners.len();
    (0..k)
        .map(|j| {
            let (a, b) = (corners[j], corners[(j + 1) % k]);
            let mut run = vec![p[a]];
            let mut i = a;
            loop {
                i = (i + 1) % n;
                run.push(p[i]);
                if i == b {
                    break;
                }
            }
            (run, false)
        })
        .collect()
}

/// The pocket: `outline` (closed, on one face of `brep`) cut `depth` into the material, on the
/// side away from `up` (the CPlane normal, toward the viewer). Returns the new body.
pub fn pocket(brep: &Geo, outline: &[Vec3], up: Vec3, depth: f64, tol: f64) -> Result<Geo, String> {
    pocket_within(brep, outline, up, depth, tol, 0.05)
}

/// [`pocket`] for an outline up to `gap` mm off the surface (an inset outline drawn in the
/// CPlane): it is projected onto the face.
pub fn pocket_within(brep: &Geo, outline: &[Vec3], up: Vec3, depth: f64, tol: f64, gap: f64) -> Result<Geo, String> {
    Ok(pullback(brep, outline, up, depth, None, tol, gap)?.body)
}

/// A Surface Pullback result: the body with the pocket, and the piece taken out (Matrix's
/// Cap: the insert that fills the pocket), both exact.
pub struct Pullback {
    pub body: Geo,
    pub cap: Geo,
}

/// Matrix Surface Pullback on an exact body. `bevel`: Matrix's Bevel Edge with its Extrude
/// Distance — the wall leans in toward a point that far below the curve, so the pocket is
/// tapered; `None` drops straight down along the surface normal.
pub fn pullback(
    brep: &Geo,
    outline: &[Vec3],
    up: Vec3,
    depth: f64,
    bevel: Option<f64>,
    tol: f64,
    gap: f64,
) -> Result<Pullback, String> {
    let Geo::Brep { faces, solid, .. } = brep else {
        return Err("the object is not a NURBS body".into());
    };
    if outline.len() < 3 || depth <= 0.0 {
        return Err("a closed curve and a positive depth are needed".into());
    }
    // The face the curve lies on: the smallest worst distance of a few curve points.
    let probe: Vec<Vec3> = even(outline, 12);
    let mut best: Option<(usize, f64)> = None;
    for (i, f) in faces.iter().enumerate() {
        let Some(s) = parts(f).and_then(|(g, _)| Srf::of(g)) else { continue };
        let worst = probe
            .iter()
            .map(|&p| {
                let (a, b) = s.closest_st(p);
                dist(s.at_st(a, b), p)
            })
            .fold(0.0f64, f64::max);
        if best.is_none_or(|(_, w)| worst < w) {
            best = Some((i, worst));
        }
    }
    let (fi, worst) = best.ok_or("the body has no NURBS faces")?;
    if worst > gap {
        return Err(format!("the curve is not on the surface ({worst:.3} mm away)"));
    }
    let (base, loops) = parts(&faces[fi]).ok_or("face")?;
    let s = Srf::of(base).ok_or("face")?;
    // The outline in runs between its sharp corners (a polygon keeps its corners; a smooth
    // curve is one closed run), each as surface parameters at even steps along it.
    let runs = split_at_corners(outline, 25.0);
    let total: f64 = runs.iter().map(|r| length(&r.0)).sum();
    let mut st_runs: Vec<(Vec<(f64, f64)>, bool)> = Vec::new();
    let mut last: Option<(f64, f64)> = None;
    for (run, closed) in &runs {
        let m = ((512.0 * length(run) / total.max(1e-12)).ceil() as usize).max(24);
        let pts = if *closed { even(run, m) } else { even_open(run, m) };
        let mut st = Vec::with_capacity(pts.len());
        for &p in &pts {
            let q = match last {
                None => s.closest_st(p),
                Some((u, v)) => s.closest_st_near(p, u, v),
            };
            last = Some(q);
            st.push(q);
        }
        st_runs.push((st, *closed));
    }
    let st0 = st_runs[0].0[0];
    // Into the material: against the face normal when the normal points toward the viewer.
    let n0 = s.normal_st(st0.0, st0.1);
    let d = if dot(n0, up) >= 0.0 { -depth } else { depth };
    let floor = offset(base, d, tol, false)?.geo;
    let fl = Srf::of(&floor).ok_or("floor")?;
    // The floor ring: straight down (the same surface parameters on the floor), or, with a
    // bevel, toward the apex `extrude` below the curve's center, met on the floor.
    let apex = bevel.map(|extrude| {
        let extrude = extrude.max(depth * 1.01);
        let all: Vec<(f64, f64)> = st_runs.iter().flat_map(|r| r.0.clone()).collect();
        let c = scale(all.iter().fold([0.0; 3], |a, &(u, v)| add(a, s.at_st(u, v))), 1.0 / all.len() as f64);
        let nn = all.iter().fold([0.0; 3], |a, &(u, v)| add(a, unit(s.normal_st(u, v))));
        (add(c, scale(unit(nn), d.signum() * extrude)), depth / extrude)
    });
    let mut walls = Vec::new();
    let (mut top, mut bottom) = (Vec::new(), Vec::new());
    for (st, closed) in &st_runs {
        let bottom_st: Vec<(f64, f64)> = match apex {
            None => st.clone(),
            Some((apex, k)) => {
                let mut prev = st[0];
                st.iter()
                    .map(|&(u, v)| {
                        let p = s.at_st(u, v);
                        let q = add(p, scale(sub(apex, p), k));
                        prev = fl.closest_st_near(q, prev.0, prev.1);
                        prev
                    })
                    .collect()
            }
        };
        let m = st.len();
        let at = |ring: &[(f64, f64)], a: f64| -> (f64, f64) {
            let x = if *closed { a.rem_euclid(1.0) * m as f64 } else { a.clamp(0.0, 1.0) * (m - 1) as f64 };
            let i = (x.floor() as usize).min(if *closed { m - 1 } else { m - 2 });
            let t = x - i as f64;
            let (p, q) = (ring[i], ring[(i + 1) % m]);
            (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t)
        };
        let wall = fit_grid(
            &|a, b| {
                let (u, v) = at(st, a);
                let (x, y) = at(&bottom_st, a);
                let (p, q) = (s.at_st(u, v), fl.at_st(x, y));
                add(p, scale(sub(q, p), b))
            },
            tol,
        )?
        .geo;
        let w = Srf::of(&wall).ok_or("wall")?;
        top.push(w.isocurve(1, 0.0));
        bottom.push(w.isocurve(1, 1.0));
        walls.push(wall);
    }    let mut rings = if loops.is_empty() { vec![boundary(&s)] } else { loops };
    rings.push(top.clone());
    let mut out: Vec<Geo> = faces.clone();
    out[fi] = Geo::Trimmed { surface: Box::new(base.clone()), loops: rings, display: None };
    out.extend(walls.iter().cloned());
    let floor_face = Geo::Trimmed { surface: Box::new(floor), loops: vec![bottom], display: None };
    out.push(floor_face.clone());
    let mut cap_faces = vec![Geo::Trimmed { surface: Box::new(base.clone()), loops: vec![top], display: None }];
    cap_faces.extend(walls);
    cap_faces.push(floor_face);
    let cap = Geo::Brep { faces: cap_faces, solid: true, display: None };
    Ok(Pullback { body: Geo::Brep { faces: out, solid: *solid, display: None }, cap })
}
#[cfg(test)]
mod tests {
    use super::*;

    fn quad(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> Geo {
        Geo::Surface {
            degree: [1, 1],
            size: [2, 2],
            points: vec![a, d, b, c],
            weights: Vec::new(),
            knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
        }
    }

    #[test]
    fn round_pocket_in_the_top_of_a_box() {
        let p = |x: f64, y: f64, z: f64| [x, y, z];
        let boxed = Geo::Brep {
            faces: vec![
                quad(p(0., 0., 0.), p(10., 0., 0.), p(10., 10., 0.), p(0., 10., 0.)),
                quad(p(0., 0., 2.), p(0., 10., 2.), p(10., 10., 2.), p(10., 0., 2.)),
                quad(p(0., 0., 0.), p(0., 0., 2.), p(10., 0., 2.), p(10., 0., 0.)),
                quad(p(0., 10., 0.), p(10., 10., 0.), p(10., 10., 2.), p(0., 10., 2.)),
                quad(p(0., 0., 0.), p(0., 10., 0.), p(0., 10., 2.), p(0., 0., 2.)),
                quad(p(10., 0., 0.), p(10., 0., 2.), p(10., 10., 2.), p(10., 10., 0.)),
            ],
            solid: true,
            display: None,
        };
        let circle: Vec<Vec3> = (0..64)
            .map(|k| {
                let a = std::f64::consts::TAU * k as f64 / 64.0;
                [5.0 + 2.0 * a.cos(), 5.0 + 2.0 * a.sin(), 2.0]
            })
            .collect();
        let g = pocket(&boxed, &circle, [0.0, 0.0, 1.0], 0.5, 0.001).unwrap();
        let Geo::Brep { faces, solid, .. } = &g else { panic!() };
        assert!(*solid && faces.len() == 8);
        // The floor lies 0.5 below the top, the wall reaches it.
        let w = Srf::of(&faces[6]).unwrap();
        for i in 0..=16 {
            let q = w.at_st(i as f64 / 16.0, 1.0);
            assert!((q[2] - 1.5).abs() < 1e-3, "wall bottom {q:?}");
            let top = w.at_st(i as f64 / 16.0, 0.0);
            assert!((top[2] - 2.0).abs() < 1e-3);
            let r = ((top[0] - 5.0).powi(2) + (top[1] - 5.0).powi(2)).sqrt();
            assert!((r - 2.0).abs() < 0.01, "{r}");
        }
        let Geo::Trimmed { surface, .. } = &faces[7] else { panic!() };
        let f = Srf::of(surface).unwrap();
        assert!((f.at_st(0.3, 0.6)[2] - 1.5).abs() < 1e-6);
    }

    #[test]
    fn bevelled_pullback_tapers_to_the_apex_and_caps() {
        let p = |x: f64, y: f64, z: f64| [x, y, z];
        let top = quad(p(0., 0., 2.), p(0., 10., 2.), p(10., 10., 2.), p(10., 0., 2.));
        let body = Geo::Brep { faces: vec![top], solid: false, display: None };
        let circle: Vec<Vec3> = (0..64)
            .map(|k| {
                let a = std::f64::consts::TAU * k as f64 / 64.0;
                [5.0 + 2.0 * a.cos(), 5.0 + 2.0 * a.sin(), 2.0]
            })
            .collect();
        let r = pullback(&body, &circle, [0.0, 0.0, 1.0], 0.5, Some(4.0), 0.001, 0.05).unwrap();
        let Geo::Brep { faces, .. } = &r.body else { panic!() };
        let w = Srf::of(&faces[1]).unwrap();
        for i in 0..=16 {
            let q = w.at_st(i as f64 / 16.0, 1.0);
            let rr = ((q[0] - 5.0).powi(2) + (q[1] - 5.0).powi(2)).sqrt();
            assert!((q[2] - 1.5).abs() < 1e-3 && (rr - 1.75).abs() < 0.01, "{q:?} {rr}");
        }
        let Geo::Brep { faces, solid, .. } = &r.cap else { panic!() };
        assert!(*solid && faces.len() == 3);
    }
}