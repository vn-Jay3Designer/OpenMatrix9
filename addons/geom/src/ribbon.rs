// SPDX-License-Identifier: LGPL-2.1-or-later
//! Exact bodies round a planar curve: its offsets piece by piece (straight pieces stay straight,
//! arcs stay arcs, corners are mitred or trimmed), the band between two offsets, and the solid
//! between two such outlines one above the other (Rhino's Slab, Rib and Boss).
use crate::exact::{self, Nc, euclid};
use om9_addon_abi::session::{Geo, Vec3, add, cross, dist, dot, norm, scale, sub, unit};

/// One closed boundary as curves end to end.
pub type Ring = Vec<Nc>;

fn line(a: Vec3, b: Vec3) -> Nc {
    Nc { degree: 1, points: [a, b].iter().map(|p| [p[0], p[1], p[2], 1.0]).collect(), knots: vec![0.0, 0.0, 1.0, 1.0] }
}

/// A curve moved by `by`.
pub fn moved(c: &Nc, by: Vec3) -> Nc {
    let mut c = c.clone();
    for p in &mut c.points {
        for i in 0..3 {
            p[i] += by[i] * p[3];
        }
    }
    c
}

fn is_line(c: &Nc) -> bool {
    c.degree == 1 && c.points.len() == 2
}

/// The unit tangent at `u` (0 to 1).
fn tangent(c: &Nc, u: f64) -> Vec3 {
    let h = 1e-6;
    unit(sub(c.eval((u + h).min(1.0)), c.eval((u - h).max(0.0))))
}

/// Centre and radius when the curve is a circular arc.
fn circle(c: &Nc) -> Option<(Vec3, f64)> {
    let (a, b, d) = (c.eval(0.0), c.eval(0.3), c.eval(0.7));
    let (u, v) = (sub(b, a), sub(d, a));
    let w = cross(u, v);
    let w2 = dot(w, w);
    if w2 < 1e-18 {
        return None;
    }
    let at = add(a, scale(add(scale(cross(w, u), dot(v, v)), scale(cross(v, w), dot(u, u))), 0.5 / w2));
    let r = dist(a, at);
    (0..=32).all(|i| (dist(c.eval(i as f64 / 32.0), at) - r).abs() < 1e-9 * r.max(1.0)).then_some((at, r))
}

/// A smooth piece offset by `d` to its left, seen against the plane normal `n`.
fn offset_piece(c: &Nc, n: Vec3, d: f64) -> Result<Nc, String> {
    let at = |u: f64| add(c.eval(u), scale(cross(n, tangent(c, u)), d));
    if is_line(c) {
        return Ok(line(at(0.0), at(1.0)));
    }
    if let Some((center, r)) = circle(c) {
        let out = dot(sub(at(0.0), c.eval(0.0)), unit(sub(c.eval(0.0), center)));
        if r + out <= 1e-9 {
            return Err("the curve is too tight for this distance".into());
        }
        let k = (r + out) / r;
        let mut c = c.clone();
        for p in &mut c.points {
            for i in 0..3 {
                p[i] = (center[i] + (p[i] / p[3] - center[i]) * k) * p[3];
            }
        }
        return Ok(c);
    }
    let closed = c.closed(1e-9);
    let mut count = (4 * c.points.len()).max(32);
    loop {
        let pts: Vec<Vec3> = (0..if closed { count } else { count + 1 }).map(|i| at(i as f64 / count as f64)).collect();
        // An offset that runs backwards has passed the centre of a bend.
        if (0..pts.len() - 1).any(|i| dot(sub(pts[i + 1], pts[i]), tangent(c, (i as f64 + 0.5) / count as f64)) <= 0.0) {
            return Err("the curve is too tight for this distance".into());
        }
        let fit = crate::interpolate(&pts, 3, closed).and_then(|g| Nc::from_geo(&g)).ok_or("the curve is too short")?;
        let off = (0..64).map(|i| {
            let p = at((i as f64 + 0.37) / 64.0);
            dist(p, fit.eval(fit.closest(p)))
        }).fold(0.0, f64::max);
        if off < 1e-5 || count >= 1024 {
            return Ok(fit);
        }
        count *= 2;
    }
}

/// Where two curves in one plane cross: the last crossing along `a`, the first along `b`.
fn crossing(a: &Nc, b: &Nc) -> Option<(f64, f64)> {
    let n = 200;
    let pa: Vec<Vec3> = (0..=n).map(|i| a.eval(i as f64 / n as f64)).collect();
    let pb: Vec<Vec3> = (0..=n).map(|i| b.eval(i as f64 / n as f64)).collect();
    let mut found = None;
    'search: for i in (0..n).rev() {
        for j in 0..n {
            let (r, s, w) = (sub(pa[i + 1], pa[i]), sub(pb[j + 1], pb[j]), sub(pb[j], pa[i]));
            let k = cross(r, s);
            let k2 = dot(k, k);
            if k2 < 1e-24 {
                continue;
            }
            let (t, u) = (dot(cross(w, s), k) / k2, dot(cross(w, r), k) / k2);
            if (-1e-9..=1.0 + 1e-9).contains(&t) && (-1e-9..=1.0 + 1e-9).contains(&u) {
                found = Some(((i as f64 + t) / n as f64, (j as f64 + u) / n as f64));
                break 'search;
            }
        }
    }
    let (mut u, mut v) = found?;
    for _ in 0..20 {
        let h = 1e-6;
        let slope = |c: &Nc, x: f64| {
            let (lo, hi) = ((x - h).max(0.0), (x + h).min(1.0));
            scale(sub(c.eval(hi), c.eval(lo)), 1.0 / (hi - lo))
        };
        let (da, db, w) = (slope(a, u), slope(b, v), sub(b.eval(v), a.eval(u)));
        let k = cross(da, db);
        let k2 = dot(k, k);
        if k2 < 1e-24 {
            break;
        }
        u = (u + dot(cross(w, db), k) / k2).clamp(0.0, 1.0);
        v = (v + dot(cross(w, da), k) / k2).clamp(0.0, 1.0);
    }
    (dist(a.eval(u), b.eval(v)) < 1e-6).then_some((u, v))
}

/// The planar curve (its smooth pieces in order) offset by `d` to its left against `n`.
pub fn offset(pieces: &[Nc], closed: bool, n: Vec3, d: f64) -> Result<Vec<Nc>, String> {
    if d.abs() < 1e-12 {
        return Ok(pieces.to_vec());
    }
    let k = pieces.len();
    let mut out: Vec<Vec<Nc>> = pieces.iter().map(|c| offset_piece(c, n, d).map(|c| vec![c])).collect::<Result<_, _>>()?;
    for i in 0..if closed { k } else { k - 1 } {
        let j = (i + 1) % k;
        if k == 1 {
            // One smooth closed piece, or one that meets itself at a corner.
            let c = &pieces[0];
            if dot(tangent(c, 1.0), tangent(c, 0.0)) > 1.0 - 1e-9 {
                continue;
            }
            return Err("split the curve at its corner first".into());
        }
        let (t0, t1) = (tangent(&pieces[i], 1.0), tangent(&pieces[j], 0.0));
        let turn = dot(cross(t0, t1), n);
        if turn.abs() < 1e-7 && dot(t0, t1) > 0.0 {
            continue;
        }
        let (n0, n1) = (cross(n, t0), cross(n, t1));
        let spread = 1.0 + dot(n0, n1);
        let corner = pieces[j].eval(0.0);
        let (last, first) = (out[i].len() - 1, 0);
        let straight = is_line(&out[i][last]) && is_line(&out[j][first]);
        if turn * d < 0.0 || straight {
            // The outside of the corner: both run on to the mitre (at most four times the
            // distance, where a spike would run away).
            if spread < 0.125 {
                if turn * d > 0.0 {
                    return Err("the curve turns back on itself".into());
                }
                let gap = line(out[i][last].eval(1.0), out[j][first].eval(0.0));
                out[i].push(gap);
                continue;
            }
            let m = add(corner, scale(add(n0, n1), d / spread));
            if is_line(&pieces[i]) {
                let a = out[i][last].eval(0.0);
                if dot(sub(m, a), t0) <= 1e-9 {
                    return Err("the distance is too large for the curve".into());
                }
                out[i][last] = line(a, m);
            } else {
                let a = out[i][last].eval(1.0);
                out[i].push(line(a, m));
            }
            if is_line(&pieces[j]) {
                let b = out[j][first].eval(1.0);
                if dot(sub(b, m), t1) <= 1e-9 {
                    return Err("the distance is too large for the curve".into());
                }
                out[j][first] = line(m, b);
            } else {
                let b = out[j][first].eval(0.0);
                out[j].insert(0, line(m, b));
            }
        } else {
            let (u, v) = crossing(&out[i][last], &out[j][first]).ok_or("the distance is too large for the curve")?;
            let cut = |c: &Nc, a: f64, b: f64| -> Option<Nc> {
                if is_line(c) { Some(line(c.eval(a), c.eval(b))) } else { c.part(a, b) }
            };
            let a = cut(&out[i][last], 0.0, u).ok_or("the distance is too large for the curve")?;
            let b = cut(&out[j][first], v, 1.0).ok_or("the distance is too large for the curve")?;
            out[i][last] = a;
            out[j][first] = b;
        }
    }
    Ok(out.into_iter().flatten().collect())
}

fn reversed(ring: &[Nc]) -> Vec<Nc> {
    ring.iter().rev().map(Nc::reversed).collect()
}

/// Twice the area a ring encloses, along `n`.
fn area(ring: &[Nc], n: Vec3) -> f64 {
    let pts = samples(ring, 32);
    let o = pts[0];
    pts.windows(2).map(|w| dot(cross(sub(w[0], o), sub(w[1], o)), n)).sum()
}

/// Points along a run of curves, every end included.
pub fn samples(ring: &[Nc], per: usize) -> Vec<Vec3> {
    let mut out = Vec::new();
    for c in ring {
        let k = if is_line(c) { 1 } else { per };
        for i in usize::from(!out.is_empty())..=k {
            out.push(c.eval(i as f64 / k as f64));
        }
    }
    out
}

/// The region between the curve's offsets `a` and `b` (left positive): one ring for an open
/// curve, the outer ring and the hole for a closed one.
pub fn band(pieces: &[Nc], closed: bool, n: Vec3, a: f64, b: f64) -> Result<Vec<Ring>, String> {
    let (a, b) = (offset(pieces, closed, n, a)?, offset(pieces, closed, n, b)?);
    if closed {
        return Ok(if area(&a, n).abs() >= area(&b, n).abs() { vec![a, b] } else { vec![b, a] });
    }
    let (sa, ea) = (a[0].eval(0.0), a[a.len() - 1].eval(1.0));
    let (sb, eb) = (b[0].eval(0.0), b[b.len() - 1].eval(1.0));
    let mut ring = a;
    ring.push(line(ea, eb));
    ring.extend(reversed(&b));
    ring.push(line(sb, sa));
    Ok(vec![ring])
}

/// The region a curve sweeps when it moves by `by` in its own plane.
pub fn swept(pieces: &[Nc], by: Vec3) -> Ring {
    let far: Vec<Nc> = pieces.iter().map(|c| moved(c, by)).collect();
    let (s, e) = (pieces[0].eval(0.0), pieces[pieces.len() - 1].eval(1.0));
    let mut ring = pieces.to_vec();
    ring.push(line(e, add(e, by)));
    ring.extend(reversed(&far));
    ring.push(line(add(s, by), s));
    ring
}

/// Rings moved by `by`.
pub fn shifted(rings: &[Ring], by: Vec3) -> Vec<Ring> {
    rings.iter().map(|r| r.iter().map(|c| moved(c, by)).collect()).collect()
}

fn cap(rings: &[Ring], n: Vec3) -> Geo {
    let pts = samples(&rings[0], 32);
    let mid = scale(pts.iter().fold([0.0; 3], |a, &p| add(a, p)), 1.0 / pts.len() as f64);
    let far = 1.05 * pts.iter().map(|&p| dist(p, mid)).fold(0.0, f64::max);
    let x = unit(cross(n, if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
    let y = cross(n, x);
    let corner = |a: f64, b: f64| add(mid, add(scale(x, a * far), scale(y, b * far)));
    let plane = Geo::Surface {
        degree: [1, 1],
        size: [2, 2],
        points: vec![corner(-1.0, -1.0), corner(-1.0, 1.0), corner(1.0, -1.0), corner(1.0, 1.0)],
        weights: Vec::new(),
        knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
    };
    let loops = rings.iter().map(|r| r.iter().map(Nc::to_geo).collect()).collect();
    Geo::Trimmed { surface: Box::new(plane), loops, display: None }
}

/// The solid between the region `bottom` and the region `top` (the same rings, piece for
/// piece), both square to `n`: a ruled wall per piece and two flat ends.
pub fn solid(bottom: &[Ring], top: &[Ring], n: Vec3) -> Option<Geo> {
    if bottom.is_empty() || bottom.len() != top.len() {
        return None;
    }
    let mut faces = Vec::new();
    for (a, b) in bottom.iter().zip(top) {
        if a.len() != b.len() || a.is_empty() {
            return None;
        }
        for (a, b) in a.iter().zip(b) {
            let mut pair = [a.clone(), b.clone()];
            if a.degree != b.degree || a.knots != b.knots {
                exact::make_compatible(&mut pair);
            }
            let rows: Vec<Vec<exact::H>> = pair[0].points.iter().zip(&pair[1].points).map(|(a, b)| vec![*a, *b]).collect();
            faces.push(exact::surface(&rows, [pair[0].degree, 1], [pair[0].knots.clone(), vec![0.0, 0.0, 1.0, 1.0]]));
        }
    }
    let n = unit(n);
    faces.push(cap(bottom, n));
    faces.push(cap(top, n));
    Some(Geo::Brep { faces, solid: true, display: None })
}

/// The mesh of a body made by [`solid`], for a mesh to be joined with it.
pub fn mesh_of(faces: &[Geo]) -> Option<crate::mesh::Mesh> {
    let mut m = crate::mesh::Mesh::default();
    let mut add_tris = |pts: &[Vec3], tris: Vec<[usize; 3]>| {
        let base = m.vertices.len() as u32;
        m.vertices.extend_from_slice(pts);
        m.triangles.extend(tris.iter().map(|t| t.map(|i| base + i as u32)));
    };
    for f in faces {
        match f {
            Geo::Surface { .. } => {
                let s = crate::nurbs::Srf::of(f)?;
                let k = if s.degree[0] == 1 && s.size[0] == 2 { 1 } else { 48 };
                let pts: Vec<Vec3> = (0..=k).flat_map(|i| [0.0, 1.0].map(|v| s.at_st(i as f64 / k as f64, v))).collect();
                add_tris(&pts, (0..k).flat_map(|i| [[2 * i, 2 * i + 2, 2 * i + 1], [2 * i + 1, 2 * i + 2, 2 * i + 3]]).collect());
            }
            Geo::Trimmed { surface, loops, .. } => {
                let s = crate::nurbs::Srf::of(surface)?;
                let (o, x) = (s.points[0], unit(sub(s.points[2], s.points[0])));
                let y = unit(sub(s.points[1], s.points[0]));
                let flat = |l: &Vec<Geo>| -> Option<Vec<[f64; 2]>> {
                    let ring = l.iter().map(Nc::from_geo).collect::<Option<Vec<_>>>()?;
                    let mut p = samples(&ring, 48);
                    p.pop();
                    Some(p.iter().map(|p| [dot(sub(*p, o), x), dot(sub(*p, o), y)]).collect())
                };
                let rings = loops.iter().map(flat).collect::<Option<Vec<_>>>()?;
                let one = crate::shapes::bridge_holes(&rings[0], &rings[1..]);
                let pts: Vec<Vec3> = one.iter().map(|q| add(o, add(scale(x, q[0]), scale(y, q[1])))).collect();
                add_tris(&pts, crate::shapes::triangulate(&one));
            }
            _ => return None,
        }
    }
    let m = oriented(crate::shapes::weld(&m, 1e-7));
    Some(m)
}

/// Every triangle turned to agree with its neighbours, the outside out.
fn oriented(mut m: crate::mesh::Mesh) -> crate::mesh::Mesh {
    let mut sides: std::collections::HashMap<(u32, u32), Vec<usize>> = Default::default();
    for (i, t) in m.triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            sides.entry((a.min(b), a.max(b))).or_default().push(i);
        }
    }
    let runs = |t: &[u32; 3], a: u32, b: u32| (0..3).any(|k| t[k] == a && t[(k + 1) % 3] == b);
    let mut done = vec![false; m.triangles.len()];
    let mut open: Vec<usize> = (0..m.triangles.len().min(1)).collect();
    while let Some(i) = open.pop() {
        done[i] = true;
        let t = m.triangles[i];
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            for &j in &sides[&(a.min(b), a.max(b))] {
                if !done[j] {
                    if runs(&m.triangles[j], a, b) {
                        m.triangles[j].swap(1, 2);
                    }
                    done[j] = true;
                    open.push(j);
                }
            }
        }
    }
    if m.volume() < 0.0 {
        m.triangles.iter_mut().for_each(|t| t.swap(1, 2));
    }
    m
}

/// Origin and unit normal of the plane a curve lies in; `None` for a straight or a bent one.
pub fn plane_of(pieces: &[Nc]) -> Option<(Vec3, Vec3)> {
    let poles: Vec<Vec3> = pieces.iter().flat_map(|c| c.points.iter().map(|p| euclid(*p))).collect();
    let o = *poles.first()?;
    let a = *poles.iter().max_by(|p, q| dist(**p, o).total_cmp(&dist(**q, o)))?;
    let size = dist(a, o);
    let x = unit(sub(a, o));
    let n = poles.iter().map(|p| cross(x, sub(*p, o))).max_by(|p, q| norm(*p).total_cmp(&norm(*q)))?;
    if norm(n) < 1e-7 * size.max(1e-9) {
        return None;
    }
    let n = unit(n);
    poles.iter().all(|p| dot(sub(*p, o), n).abs() < 1e-6 * size.max(1.0)).then_some((o, n))
}

#[cfg(test)]
mod tests {
    use super::*;
    const Z: Vec3 = [0.0, 0.0, 1.0];

    fn poly(p: &[Vec3], closed: bool) -> Vec<Nc> {
        Nc::from_geo(&Geo::Polyline { points: p.to_vec(), closed }).unwrap().smooth_pieces()
    }

    #[test]
    fn bands_have_the_area_of_thickness_times_length() {
        // A right angle, open: mitred, so the band is thickness × centre line.
        let l = poly(&[[0.0, 0.0, 0.0], [5.0, 0.0, 0.0], [5.0, 3.0, 0.0]], false);
        let b = band(&l, false, Z, 0.5, -0.5).unwrap();
        assert!((area(&b[0], Z).abs() / 2.0 - 8.0).abs() < 1e-9);
        // A square: outer 5×5 less inner 3×3.
        let s = poly(&[[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 4.0, 0.0], [0.0, 4.0, 0.0]], true);
        let b = band(&s, true, Z, 0.5, -0.5).unwrap();
        assert!((area(&b[0], Z).abs() / 2.0 - 25.0).abs() < 1e-9 && (area(&b[1], Z).abs() / 2.0 - 9.0).abs() < 1e-9);
        // A circle stays a circle.
        let c = exact::arc([1.0, 2.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 3.0, std::f64::consts::TAU).smooth_pieces();
        for ring in band(&c, true, Z, 0.5, -0.5).unwrap() {
            let (at, r) = circle(&ring[0]).unwrap();
            assert!(dist(at, [1.0, 2.0, 0.0]) < 1e-9 && ((r - 3.5).abs() < 1e-9 || (r - 2.5).abs() < 1e-9));
        }
        // A half circle closed by its diameter: a corner between an arc and a line, both ways.
        let mut d = exact::arc([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 3.0, std::f64::consts::PI).smooth_pieces();
        d.push(line([-3.0, 0.0, 0.0], [3.0, 0.0, 0.0]));
        for off in [0.5, -0.5] {
            let ring = offset(&d, true, Z, off).unwrap();
            for i in 0..ring.len() {
                assert!(dist(ring[i].eval(1.0), ring[(i + 1) % ring.len()].eval(0.0)) < 1e-6, "{off}: piece {i}");
            }
        }
        let inner = area(&offset(&d, true, Z, 0.5).unwrap(), Z) / 2.0;
        // A 2.5 circle above y = 0.5 (the area is taken from chords).
        let (r, h) = (2.5f64, 0.5f64);
        let expected = r * r * (h / r).acos() - h * (r * r - h * h).sqrt();
        assert!((inner - expected).abs() < 2e-2, "{inner} {expected}");
    }
}
