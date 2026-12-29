// SPDX-License-Identifier: LGPL-2.1-or-later
//! Flat drawings of solid objects (Make 2-D Drawing): curves seen in a view, laid flat, split
//! where they pass behind something, and with what coincides on the paper drawn once.
use crate::geometry::{Curve, NurbsCurve, Point3};
use crate::{Error, Result, budget::Limits, curve_ops};

type P2 = [f64; 2];

fn dot(a: Point3, b: Point3) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn sub(a: Point3, b: Point3) -> Point3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn cross(a: Point3, b: Point3) -> Point3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: Point3) -> Option<Point3> {
    let l = dot(a, a).sqrt();
    (l > 1e-12).then(|| a.map(|v| v / l))
}
fn far(a: P2, b: P2) -> f64 { (a[0] - b[0]).hypot(a[1] - b[1]) }

/// A direction to look in, from an eye at a distance in a perspective view.
#[derive(Debug, Clone, Copy)]
pub struct Sight {
    pub origin: Point3,
    pub right: Point3,
    pub up: Point3,
    pub towards: Point3,
    /// How far in front of `origin` the eye is. `None`: a parallel view.
    pub eye: Option<f64>,
}

impl Sight {
    /// Looking `towards`, with `up` as near to upright as it can be.
    pub fn new(origin: Point3, towards: Point3, up: Point3, eye: Option<f64>) -> Result<Self> {
        let towards = unit(towards).ok_or(Error::Invalid("drawing view direction"))?;
        let right = unit(cross(towards, up)).ok_or(Error::Invalid("drawing view up direction"))?;
        if eye.is_some_and(|d| !(d.is_finite() && d > 0.0)) { return Err(Error::Invalid("drawing eye")); }
        Ok(Self { origin, right, up: cross(right, towards), towards, eye })
    }
    /// Place on the paper, and a depth that stays linear across a flat face.
    fn see(&self, p: Point3) -> Option<[f64; 3]> {
        let d = sub(p, self.origin);
        let (x, y, z) = (dot(d, self.right), dot(d, self.up), dot(d, self.towards));
        match self.eye {
            None => Some([x, y, z]),
            Some(e) => {
                let away = z + e;
                (away > e * 1e-3).then(|| [x * e / away, y * e / away, e - e * e / away])
            }
        }
    }
    /// The curve as it falls on the paper. A projection keeps a rational curve rational, so
    /// this is exact.
    fn lay(&self, curve: &NurbsCurve) -> Option<NurbsCurve> {
        let mut flat = curve.clone();
        for (pole, weight) in flat.poles.iter_mut().zip(&mut flat.weights) {
            if let Some(e) = self.eye {
                *weight *= (dot(sub(*pole, self.origin), self.towards) + e) / e;
            }
            let [x, y, _] = self.see(*pole)?;
            *pole = [x, y, 0.0];
        }
        Some(flat)
    }
}

/// A curve of an object to draw.
#[derive(Debug, Clone)]
pub struct Stroke {
    pub curve: Curve,
    /// Between two faces that run smoothly into each other.
    pub tangent: bool,
    pub object: usize,
}

/// A part of a stroke on the paper (z = 0).
#[derive(Debug, Clone)]
pub struct Drawn {
    pub curve: Curve,
    pub hidden: bool,
    pub tangent: bool,
    pub object: usize,
}

/// Paper squares with the items that touch them.
struct Squares {
    low: P2,
    step: f64,
    size: [usize; 2],
    items: Vec<Vec<u32>>,
}

impl Squares {
    fn new(low: P2, high: P2, count: usize) -> Self {
        let [w, h] = [(high[0] - low[0]).max(1e-6), (high[1] - low[1]).max(1e-6)];
        let step = (w * h / count.clamp(1, 1 << 18) as f64).sqrt().max(w.max(h) / 1024.0);
        let size = [(w / step) as usize + 1, (h / step) as usize + 1];
        Self { low, step, size, items: vec![Vec::new(); size[0] * size[1]] }
    }
    fn cell(&self, p: P2) -> [usize; 2] {
        std::array::from_fn(|i| (((p[i] - self.low[i]) / self.step).max(0.0) as usize).min(self.size[i] - 1))
    }
    fn add(&mut self, low: P2, high: P2, item: u32) {
        let (a, b) = (self.cell(low), self.cell(high));
        for y in a[1]..=b[1] { for x in a[0]..=b[0] { self.items[y * self.size[0] + x].push(item); } }
    }
    fn at(&self, p: P2) -> &[u32] {
        let [x, y] = self.cell(p);
        &self.items[y * self.size[0] + x]
    }
}

struct Paper {
    faces: Vec<[[f64; 3]; 3]>,
    squares: Squares,
    /// How far in front something must be to hide a point: the display's own coarseness.
    margin: f64,
}

impl Paper {
    fn covered(&self, p: P2, depth: f64) -> bool {
        self.squares.at(p).iter().any(|i| {
            let [a, b, c] = &self.faces[*i as usize];
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            let v = ((p[0] - a[0]) * (c[1] - a[1]) - (p[1] - a[1]) * (c[0] - a[0])) / area;
            let w = ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / area;
            v >= 0.0 && w >= 0.0 && v + w <= 1.0 && a[2] + v * (b[2] - a[2]) + w * (c[2] - a[2]) < depth - self.margin
        })
    }
}

/// Straight bits already on the paper.
struct Ink {
    bits: Vec<[P2; 2]>,
    squares: Squares,
}

impl Ink {
    /// Whether a line through `p` along `way` is already there.
    fn has(&self, p: P2, way: P2, near: f64) -> bool {
        self.squares.at(p).iter().any(|i| {
            let [a, b] = self.bits[*i as usize];
            let d = [b[0] - a[0], b[1] - a[1]];
            let l = d[0].hypot(d[1]);
            if l < 1e-12 { return false; }
            let t = ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / (l * l);
            let turn = (d[0] * way[1] - d[1] * way[0]).abs() / l;
            let slack = near / l;
            turn < 0.1 && t > -slack && t < 1.0 + slack
                && far(p, [a[0] + d[0] * t.clamp(0.0, 1.0), a[1] + d[1] * t.clamp(0.0, 1.0)]) < near
        })
    }
    fn add(&mut self, points: &[P2], near: f64) {
        for w in points.windows(2) {
            let low = std::array::from_fn(|i| w[0][i].min(w[1][i]) - near);
            let high = std::array::from_fn(|i| w[0][i].max(w[1][i]) + near);
            self.squares.add(low, high, self.bits.len() as u32);
            self.bits.push([w[0], w[1]]);
        }
    }
}

/// The parts of `[from, to]` where `what` keeps one answer. Parts too short to see join the one
/// before.
fn runs(from: f64, to: f64, count: usize, short: f64, what: &dyn Fn(f64) -> bool) -> Vec<(f64, f64, bool)> {
    let at = |i: f64| from + (to - from) * i / count as f64;
    // Asked between the stops, never at the ends, where a curve touches its neighbours.
    let mut last = (at(0.5), what(at(0.5)));
    let mut out = vec![(from, to, last.1)];
    for i in 1..count {
        let t = at(i as f64 + 0.5);
        let now = what(t);
        if now != last.1 {
            let (mut a, mut b) = (last.0, t);
            for _ in 0..24 {
                let m = (a + b) / 2.0;
                if what(m) == last.1 { a = m } else { b = m }
            }
            let cut = (a + b) / 2.0;
            out.last_mut().expect("a run").1 = cut;
            out.push((cut, to, now));
        }
        last = (t, now);
    }
    let mut joined: Vec<(f64, f64, bool)> = Vec::new();
    for run in out {
        match joined.last_mut() {
            Some(before) if run.2 == before.2 || run.1 - run.0 < short => before.1 = run.1,
            Some(before) if joined_is_short(before, short) => *before = (before.0, run.1, run.2),
            _ => joined.push(run),
        }
    }
    joined
}

fn joined_is_short(run: &(f64, f64, bool), short: f64) -> bool { run.1 - run.0 < short }

/// Draw `strokes` as seen by `sight`, hidden behind `faces`. `coarse` is how far the faces may
/// lie from the true surfaces.
pub fn draw(strokes: &[Stroke], faces: &[[Point3; 3]], sight: &Sight, coarse: f64, hidden: bool, limits: &Limits) -> Result<Vec<Drawn>> {
    let mut seen: Vec<[[f64; 3]; 3]> = Vec::with_capacity(faces.len());
    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for face in faces {
        let Some(f) = (|| Some([sight.see(face[0])?, sight.see(face[1])?, sight.see(face[2])?]))() else { continue };
        for p in &f { for i in 0..2 { low[i] = low[i].min(p[i]); high[i] = high[i].max(p[i]); } }
        let area = (f[1][0] - f[0][0]) * (f[2][1] - f[0][1]) - (f[1][1] - f[0][1]) * (f[2][0] - f[0][0]);
        // A face seen edge-on hides nothing.
        if area.abs() > 1e-12 { seen.push(f); }
    }
    struct Line { flat: NurbsCurve, curve: Curve, points: Vec<P2>, depth: f64, stroke: usize, length: f64 }
    let mut lines = Vec::new();
    for (stroke, s) in strokes.iter().enumerate() {
        let Curve::Nurbs(curve) = &s.curve else { return Err(Error::Invalid("drawing curve")) };
        let flat = sight.lay(curve).ok_or(Error::Invalid("the camera stands inside the objects; move it back"))?;
        let samples = curve_ops::sample_curve(&s.curve, (curve.poles.len() * 8).clamp(33, 1025), limits)?;
        let mut depth = 0.0;
        let mut points = Vec::with_capacity(samples.len());
        for p in &samples {
            let [x, y, z] = sight.see(*p).ok_or(Error::Invalid("the camera stands inside the objects; move it back"))?;
            for (i, v) in [x, y].into_iter().enumerate() { low[i] = low[i].min(v); high[i] = high[i].max(v); }
            depth += z / samples.len() as f64;
            points.push([x, y]);
        }
        let length = points.windows(2).map(|w| far(w[0], w[1])).sum::<f64>();
        // An edge seen end-on is a dot.
        if length > coarse.max(1e-4) { lines.push(Line { flat, curve: s.curve.clone(), points, depth, stroke, length }); }
    }
    if lines.is_empty() { return Ok(Vec::new()); }
    let size = far(low, high);
    let mut squares = Squares::new(low, high, seen.len());
    for (i, f) in seen.iter().enumerate() {
        squares.add(std::array::from_fn(|k| f[0][k].min(f[1][k]).min(f[2][k])), std::array::from_fn(|k| f[0][k].max(f[1][k]).max(f[2][k])), i as u32);
    }
    let paper = Paper { faces: seen, squares, margin: coarse * 3.0 + size * 1e-6 };
    let near = (coarse * 0.5).max(size * 1e-6);
    let aside = coarse * 2.0;

    // Seen parts first and the nearest first: what falls on them is not drawn again.
    let mut parts: Vec<(usize, f64, f64, bool)> = Vec::new();
    let count = |l: &Line| ((l.length / size * 400.0) as usize).clamp(24, 600).max(l.flat.poles.len().min(1000) * 2);
    for (i, line) in lines.iter().enumerate() {
        let shown = |t: f64| {
            let place = |t: f64| curve_ops::point_at(&line.curve, t.clamp(0.0, 1.0), limits).ok().and_then(|p| sight.see(p));
            let (Some(p), Some(a), Some(b)) = (place(t), place(t - 1e-4), place(t + 1e-4)) else { return true };
            let way = [b[0] - a[0], b[1] - a[1]];
            let l = way[0].hypot(way[1]).max(1e-12);
            let n = [-way[1] / l * aside, way[0] / l * aside];
            // An edge shows when it can be seen from either side of it.
            [[0.0; 2], n, [-n[0], -n[1]]].iter().any(|n| !paper.covered([p[0] + n[0], p[1] + n[1]], p[2]))
        };
        let short = (coarse * 8.0 / line.length).min(0.25);
        parts.extend(runs(0.0, 1.0, count(line), short, &shown).into_iter().map(|(a, b, on)| (i, a, b, !on)));
    }
    parts.sort_by(|a, b| a.3.cmp(&b.3).then(strokes[lines[a.0].stroke].tangent.cmp(&strokes[lines[b.0].stroke].tangent))
        .then(lines[a.0].depth.total_cmp(&lines[b.0].depth)));
    let total: usize = lines.iter().map(|l| l.points.len()).sum();
    let mut ink = Ink { bits: Vec::new(), squares: Squares::new(low, high, total) };
    let mut out = Vec::new();
    for (i, from, to, behind) in parts {
        if behind && !hidden { continue; }
        let line = &lines[i];
        let flat = Curve::Nurbs(line.flat.clone());
        let place = |t: f64| curve_ops::point_at(&flat, t.clamp(0.0, 1.0), limits).map(|p| [p[0], p[1]]);
        let fresh = |t: f64| {
            let (Ok(p), Ok(a), Ok(b)) = (place(t), place(t - 1e-4), place(t + 1e-4)) else { return false };
            let l = far(a, b);
            l < 1e-12 || !ink.has(p, [(b[0] - a[0]) / l, (b[1] - a[1]) / l], near)
        };
        let n = ((count(line) as f64 * (to - from)) as usize).max(12);
        let short = (coarse * 8.0 / line.length).min((to - from) * 0.25);
        for (a, b, new) in runs(from, to, n, short, &fresh) {
            if !new { continue; }
            let points = (0..=n.max(32)).map(|k| place(a + (b - a) * k as f64 / n.max(32) as f64)).collect::<Result<Vec<_>>>()?;
            let curve = match straight(&points, size * 1e-7) {
                Some([p, q]) if far(p, q) < near => continue,
                Some([p, q]) => {
                    ink.add(&[p, q], near);
                    Curve::Line { start: [p[0], p[1], 0.0], end: [q[0], q[1], 0.0], domain: [0.0, far(p, q)] }
                }
                None => {
                    ink.add(&points, near);
                    if a <= 0.0 && b >= 1.0 { flat.clone() } else { curve_ops::trim_curve_by_parameter(&flat, a, b, limits)? }
                }
            };
            let s = &strokes[line.stroke];
            out.push(Drawn { curve, hidden: behind, tangent: s.tangent, object: s.object });
        }
    }
    Ok(out)
}

/// The ends of a straight run of points (a circle seen from the side goes there and back).
fn straight(points: &[P2], near: f64) -> Option<[P2; 2]> {
    let a = points[0];
    let b = *points.iter().max_by(|p, q| far(a, **p).total_cmp(&far(a, **q)))?;
    let l = far(a, b);
    if l < near { return Some([a, b]); }
    let way = [(b[0] - a[0]) / l, (b[1] - a[1]) / l];
    let (mut low, mut high) = (0.0f64, l);
    for p in points {
        let d = [p[0] - a[0], p[1] - a[1]];
        if (d[0] * way[1] - d[1] * way[0]).abs() > near { return None; }
        let t = d[0] * way[0] + d[1] * way[1];
        low = low.min(t);
        high = high.max(t);
    }
    Some([[a[0] + way[0] * low, a[1] + way[1] * low], [a[0] + way[0] * high, a[1] + way[1] * high]])
}

/// Outline and creases (sharper than 30 degrees) of a triangle mesh, for objects without exact
/// faces.
pub fn mesh_strokes(points: &[Point3], triangles: &[[u32; 3]], sight: &Sight, creases: bool, limits: &Limits) -> Result<Vec<Curve>> {
    let mut same = std::collections::HashMap::<[i64; 3], u32>::new();
    let at: Vec<u32> = points.iter().enumerate()
        .map(|(i, p)| *same.entry(p.map(|v| (v * 1e6).round() as i64)).or_insert(i as u32)).collect();
    let mut edges = std::collections::BTreeMap::<(u32, u32), Vec<Point3>>::new();
    for t in triangles {
        let t = t.map(|i| at[i as usize]);
        let [a, b, c] = t.map(|i| points[i as usize]);
        let Some(n) = unit(cross(sub(b, a), sub(c, a))) else { continue };
        for k in 0..3 {
            let (i, j) = (t[k], t[(k + 1) % 3]);
            edges.entry((i.min(j), i.max(j))).or_default().push(n);
        }
    }
    let eye = sight.eye.map(|e| std::array::from_fn(|i| sight.origin[i] - sight.towards[i] * e));
    let mut kept = Vec::new();
    for ((i, j), normals) in edges {
        let (a, b) = (points[i as usize], points[j as usize]);
        let ray = eye.map_or(sight.towards, |e| sub(a, e));
        let keep = match normals.as_slice() {
            [n, m] => (dot(*n, ray) > 0.0) != (dot(*m, ray) > 0.0) || creases && dot(*n, *m) < 30f64.to_radians().cos(),
            _ => true,
        };
        if keep { kept.push(curve_ops::line_to_nurbs(a, b, limits)?); }
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(at: f64) -> (Vec<Stroke>, Vec<[Point3; 3]>) {
        let v: Vec<Point3> = (0..8).map(|i| [f64::from(i & 1) * 2.0, f64::from(i >> 1 & 1) * 2.0, at + f64::from(i >> 2 & 1) * 2.0]).collect();
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [1, 3, 7, 5], [3, 2, 6, 7], [2, 0, 4, 6]];
        let faces: Vec<[u32; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
        let sight = Sight::new([0.0; 3], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0], None).unwrap();
        let strokes = mesh_strokes(&v, &faces, &sight, true, &Limits::default()).unwrap().into_iter()
            .map(|curve| Stroke { curve, tangent: false, object: 0 }).collect();
        (strokes, faces.iter().map(|t| t.map(|i| v[i as usize])).collect())
    }
    fn length(d: &[Drawn], hidden: bool) -> f64 {
        d.iter().filter(|d| d.hidden == hidden)
            .map(|d| curve_ops::sample_curve(&d.curve, 65, &Limits::default()).unwrap().windows(2).map(|w| { let s = sub(w[1], w[0]); dot(s, s).sqrt() }).sum::<f64>()).sum()
    }

    #[test]
    fn a_cube_from_above_is_one_square() {
        let (s, f) = cube(0.0);
        let sight = Sight::new([0.0; 3], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0], None).unwrap();
        let d = draw(&s, &f, &sight, 0.01, true, &Limits::default()).unwrap();
        assert_eq!(d.len(), 4);
        assert!((length(&d, false) - 8.0).abs() < 1e-9);
    }

    #[test]
    fn a_cube_from_a_corner_hides_three_edges() {
        let (s, f) = cube(0.0);
        let sight = Sight::new([1.0; 3], [-1.0, -1.0, -1.0], [0.0, 0.0, 1.0], None).unwrap();
        // The far corner lies right behind the near one, so its edges fall on the seen ones.
        let d = draw(&s, &f, &sight, 0.01, true, &Limits::default()).unwrap();
        assert!((length(&d, false) - 9.0 * 2.0 * (2.0f64 / 3.0).sqrt()).abs() < 1e-6, "{}", length(&d, false));
        let turned = Sight::new([1.0; 3], [-1.0, -2.0, -1.5], [0.0, 0.0, 1.0], None).unwrap();
        let d = draw(&s, &f, &turned, 0.01, true, &Limits::default()).unwrap();
        assert!(length(&d, true) > 3.0, "{}", length(&d, true));
        assert!(draw(&s, &f, &turned, 0.01, false, &Limits::default()).unwrap().iter().all(|d| !d.hidden));
    }

    #[test]
    fn a_line_is_cut_where_it_goes_behind() {
        let (_, f) = cube(0.0);
        let line = curve_ops::line_to_nurbs([-3.0, 1.0, -1.0], [5.0, 1.0, -1.0], &Limits::default()).unwrap();
        let sight = Sight::new([0.0; 3], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0], None).unwrap();
        let d = draw(&[Stroke { curve: line, tangent: false, object: 0 }], &f, &sight, 0.001, true, &Limits::default()).unwrap();
        assert_eq!(d.len(), 3);
        assert!((length(&d, true) - 2.0).abs() < 0.01, "{}", length(&d, true));
    }

    #[test]
    fn perspective_makes_far_things_smaller() {
        let (s, f) = cube(-2.0);
        let sight = Sight::new([1.0, 1.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0], Some(10.0)).unwrap();
        let d = draw(&s, &f, &sight, 0.001, true, &Limits::default()).unwrap();
        assert!((length(&d, false) - 8.0).abs() < 1e-6, "{}", length(&d, false));
        assert!(length(&d, true) > 6.0);
    }
}
