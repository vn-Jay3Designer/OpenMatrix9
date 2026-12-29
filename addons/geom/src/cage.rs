// SPDX-License-Identifier: LGPL-2.1-or-later
//! The control objects of Cage Edit: a line, a rectangle or a box of B-spline control points,
//! and the objects that follow them. The record is kept with the cage, with the objects as they
//! were before it, so moving its points later (Points On, the manipulator) shapes them again.
use crate::mesh::Frame;
use crate::path::frame_matrix;
use om9_addon_abi::session::{Geo, Selected, SelectedMesh, Vec3, add, cross, dist, dot, norm, scale, sub, unit};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cage {
    /// Points in each direction; 1 where the control object has no extent.
    pub count: [usize; 3],
    pub degree: [usize; 3],
    pub origin: Vec3,
    /// The box's three edges, at right angles (a unit vector where `count` is 1).
    pub axes: [Vec3; 3],
    /// The control points as they are now, z running fastest.
    pub now: Vec<Vec3>,
    /// Region to edit = Local: how far past the cage the change dies out (mm).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub falloff: Option<f64>,
    #[serde(default)]
    pub captives: Vec<Captive>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Captive {
    pub id: String,
    /// The object before the cage; none for one that only moves (a stone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Geo>,
    /// Stones: the middle before the cage, and how far the cage has carried it since.
    pub center: Vec3,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carried: Option<[f64; 16]>,
    /// How the object looked when the cage last shaped it: another change frees it.
    #[serde(default)]
    pub mark: Mark,
}

/// Enough of a shape to tell whether something else changed it.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Mark {
    pub faces: usize,
    pub min: Vec3,
    pub max: Vec3,
}

impl Mark {
    pub fn of(g: &Geo) -> Mark {
        fn points(g: &Geo, out: &mut Vec<Vec3>, faces: &mut usize) {
            *faces += 1;
            match g {
                Geo::Point { point } => out.push(*point),
                Geo::Line { start, end } => out.extend([*start, *end]),
                Geo::Polyline { points, .. } | Geo::Nurbs { points, .. } | Geo::Surface { points, .. } => out.extend(points),
                Geo::Trimmed { surface, .. } => { *faces -= 1; points(surface, out, faces) }
                Geo::Brep { faces: all, .. } => { *faces -= 1; for f in all { points(f, out, faces) } }
                Geo::Mesh { vertices, .. } | Geo::Cage { vertices, .. } => out.extend(vertices),
                g => out.extend((0..=16).filter_map(|i| crate::eval_geo(g, i as f64 / 16.0))),
            }
        }
        let (mut p, mut faces) = (Vec::new(), 0);
        points(g, &mut p, &mut faces);
        let mut m = Mark { faces, min: [f64::MAX; 3], max: [f64::MIN; 3] };
        for q in p { for i in 0..3 { m.min[i] = m.min[i].min(q[i]); m.max[i] = m.max[i].max(q[i]); } }
        m
    }
    pub fn same(&self, other: &Mark) -> bool {
        self.faces == other.faces && dist(self.min, other.min) < 2e-3 && dist(self.max, other.max) < 2e-3
    }
}

/// `f` close to `c`, as a move that keeps shape and size.
pub fn rigid_move(f: &dyn Fn(Vec3) -> Vec3, c: Vec3) -> [f64; 16] {
    const H: f64 = 1e-4;
    let along = |d: Vec3| sub(f(add(c, scale(d, H))), f(sub(c, scale(d, H))));
    let (x, y) = (along([1.0, 0.0, 0.0]), along([0.0, 1.0, 0.0]));
    let z = cross(x, y);
    let z = if dot(z, along([0.0, 0.0, 1.0])) < 0.0 { scale(z, -1.0) } else { z };
    frame_matrix(&Frame::new(c, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]), &Frame::new(f(c), z, x), 1.0)
}

/// Clamped uniform knots on 0..1.
fn knots(count: usize, degree: usize) -> Vec<f64> {
    let spans = (count - degree) as f64;
    (0..count + degree + 1).map(|i| (i.saturating_sub(degree) as f64 / spans).min(1.0)).collect()
}

/// The basis functions and their derivatives at `t` in 0..1.
fn basis(count: usize, degree: usize, t: f64) -> (Vec<f64>, Vec<f64>) {
    if count < 2 { return (vec![1.0], vec![0.0]); }
    let k = knots(count, degree);
    let span = (degree..count).rev().find(|&i| t >= k[i]).unwrap_or(degree);
    let mut n = vec![0.0; count + degree];
    n[span] = 1.0;
    let mut lower = n.clone();
    for p in 1..=degree {
        lower.copy_from_slice(&n);
        for i in span - p..=span {
            let part = |a: f64, b: f64, v: f64| if b > a { v / (b - a) } else { 0.0 };
            n[i] = (t - k[i]) * part(k[i], k[i + p], lower[i]) + (k[i + p + 1] - t) * part(k[i + 1], k[i + p + 1], lower[i + 1]);
        }
    }
    let d = (0..count).map(|i| {
        let part = |a: f64, b: f64, v: f64| if b > a { v / (b - a) } else { 0.0 };
        degree as f64 * (part(k[i], k[i + degree], lower[i]) - part(k[i + 1], k[i + degree + 1], lower[i + 1]))
    }).collect();
    n.truncate(count);
    (n, d)
}

fn nearest(points: impl Iterator<Item = Vec3>, p: Vec3) -> Option<usize> {
    points.map(|q| dist(p, q)).enumerate().min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
}

impl Cage {
    /// A cage over the box `origin` + `axes`, its points where they leave everything as it is.
    pub fn new(origin: Vec3, axes: [Vec3; 3], count: [usize; 3], degree: [usize; 3], falloff: Option<f64>) -> Cage {
        let count = count.map(|n| n.clamp(1, 20));
        let degree = std::array::from_fn(|i| degree[i].clamp(1, 11).min(count[i].max(2) - 1));
        let mut c = Cage { count, degree, origin, axes, now: Vec::new(), falloff, captives: Vec::new() };
        c.now = c.rest();
        c
    }

    fn rest(&self) -> Vec<Vec3> {
        let at: [Vec<f64>; 3] = std::array::from_fn(|d| {
            let (n, p) = (self.count[d], self.degree[d]);
            if n < 2 { return vec![0.0]; }
            let k = knots(n, p);
            (0..n).map(|i| k[i + 1..=i + p].iter().sum::<f64>() / p as f64).collect()
        });
        let mut out = Vec::new();
        for &x in &at[0] { for &y in &at[1] { for &z in &at[2] { out.push(self.corner([x, y, z])); } } }
        out
    }

    fn corner(&self, t: Vec3) -> Vec3 {
        (0..3).fold(self.origin, |p, i| add(p, scale(self.axes[i], t[i])))
    }

    pub fn index(&self, i: [usize; 3]) -> usize { (i[0] * self.count[1] + i[1]) * self.count[2] + i[2] }
    pub fn place(&self, k: usize) -> [usize; 3] {
        [k / (self.count[1] * self.count[2]), k / self.count[2] % self.count[1], k % self.count[2]]
    }

    /// The point at `t` of the shaped cage and its derivatives, straight on past the ends.
    fn eval(&self, t: Vec3) -> (Vec3, [Vec3; 3]) {
        let held: Vec3 = std::array::from_fn(|i| if self.count[i] > 1 { t[i].clamp(0.0, 1.0) } else { 0.0 });
        let b: [(Vec<f64>, Vec<f64>); 3] = std::array::from_fn(|i| basis(self.count[i], self.degree[i], held[i]));
        let (mut p, mut d) = ([0.0; 3], [[0.0; 3]; 3]);
        for (k, q) in self.now.iter().enumerate() {
            let [x, y, z] = self.place(k);
            let (n, m) = ([b[0].0[x], b[1].0[y], b[2].0[z]], [b[0].1[x], b[1].1[y], b[2].1[z]]);
            p = add(p, scale(*q, n[0] * n[1] * n[2]));
            d[0] = add(d[0], scale(*q, m[0] * n[1] * n[2]));
            d[1] = add(d[1], scale(*q, n[0] * m[1] * n[2]));
            d[2] = add(d[2], scale(*q, n[0] * n[1] * m[2]));
        }
        for i in 0..3 { if self.count[i] > 1 { p = add(p, scale(d[i], t[i] - held[i])); } }
        (p, d)
    }

    /// Where the shaped cage takes a point.
    pub fn map(&self, p: Vec3) -> Vec3 {
        let q = sub(p, self.origin);
        let t: Vec3 = std::array::from_fn(|i| dot(q, self.axes[i]) / dot(self.axes[i], self.axes[i]));
        let (base, d) = self.eval(t);
        let live: Vec<usize> = (0..3).filter(|&i| self.count[i] > 1).collect();
        let to = match live[..] {
            [_, _, _] => base,
            // A sheet: what stands off it keeps its height along the normal.
            [a, b] => {
                let c = 3 - a - b;
                let n = cross(d[a], d[b]);
                let n = if dot(cross(self.axes[a], self.axes[b]), self.axes[c]) < 0.0 { scale(n, -1.0) } else { n };
                if norm(n) < 1e-12 { return p; }
                add(base, scale(unit(n), t[c] * norm(self.axes[c])))
            }
            // A line: what lies round it turns with its direction.
            [a] => {
                let off = sub(q, scale(self.axes[a], t[a]));
                let (from, to) = (unit(self.axes[a]), d[a]);
                if norm(to) < 1e-12 { return p; }
                let to = unit(to);
                let (w, c) = (cross(from, to), dot(from, to));
                let turned = if c < -1.0 + 1e-12 { scale(off, -1.0) } else {
                    let wo = cross(w, off);
                    add(off, add(wo, scale(cross(w, wo), 1.0 / (1.0 + c))))
                };
                add(base, turned)
            }
            _ => p,
        };
        let Some(reach) = self.falloff else { return to };
        let out: f64 = (0..3).map(|i| {
            let l = norm(self.axes[i]);
            if self.count[i] > 1 { (-t[i]).max(t[i] - 1.0).max(0.0) * l } else { t[i].abs() * l }
        }).map(|x| x * x).sum::<f64>().sqrt();
        if out <= 0.0 { return to; }
        if out >= reach { return p; }
        let s = 1.0 - out / reach;
        add(p, scale(sub(to, p), s * s * (3.0 - 2.0 * s)))
    }

    /// The order in which one polyline passes along every edge of the cage.
    fn walk(&self) -> Vec<usize> {
        let mut seen = std::collections::BTreeSet::new();
        let (mut path, mut stack) = (vec![0], vec![0]);
        while let Some(&at) = stack.last() {
            let here = self.place(at);
            let next = (0..3).flat_map(|a| [(a, 1i64), (a, -1)]).find_map(|(a, s)| {
                let v = here[a] as i64 + s;
                if v < 0 || v >= self.count[a] as i64 { return None; }
                let mut to = here;
                to[a] = v as usize;
                let to = self.index(to);
                (!seen.contains(&(at.min(to), at.max(to)))).then_some(to)
            });
            match next {
                Some(to) => { seen.insert((at.min(to), at.max(to))); path.push(to); stack.push(to); }
                None => { stack.pop(); if let Some(&back) = stack.last() { path.push(back); } }
            }
            if seen.len() == self.edges() { break; }
        }
        path
    }

    fn edges(&self) -> usize {
        let [x, y, z] = self.count;
        (x - 1) * y * z + x * (y - 1) * z + x * y * (z - 1)
    }

    /// The cage as an object: its edges as one polyline, a vertex at each control point.
    pub fn wire(&self) -> Geo {
        Geo::Polyline { points: self.walk().into_iter().map(|k| self.now[k]).collect(), closed: false }
    }

    /// Take the control points from the cage object after it was moved or its points dragged.
    /// `None` when it no longer has this cage's points.
    pub fn read(&self, points: &[Vec3]) -> Option<Cage> {
        let walk = self.walk();
        if walk.len() != points.len() { return None; }
        let mut c = self.clone();
        let mut far = vec![-1.0; self.now.len()];
        for (&k, &p) in walk.iter().zip(points) {
            // The line passes a control point several times: the one that was dragged counts.
            let d = dist(p, self.now[k]);
            if d > far[k] { far[k] = d; c.now[k] = p; }
        }
        Some(c)
    }

    pub fn moved(&self, other: &Cage) -> bool {
        self.now.iter().zip(&other.now).any(|(a, b)| dist(*a, *b) > 1e-7)
    }

    pub fn closest(&self, p: Vec3, sight: Option<(Vec3, Vec3)>, up: Vec3) -> Option<usize> {
        let (o, d) = sight.unwrap_or((p, unit(up)));
        nearest(self.now.iter().map(|q| {
            let off = sub(*q, o);
            // Of points behind each other the nearer one to the eye, by a hair.
            let along = dot(off, d);
            add(sub(off, scale(d, along)), scale(d, along * 1e-9))
        }), [0.0; 3])
    }

    /// Objects taken into the cage, as they are now.
    pub fn capture<'a>(&mut self, objects: impl IntoIterator<Item = &'a Selected>) {
        for s in objects {
            let center = scale(add(s.bbox[0], s.bbox[1]), 0.5);
            let before = if s.gem.is_some() { None } else {
                s.exact.clone().or_else(|| s.mesh.as_ref().map(|m| Geo::Mesh {
                    name: s.name.clone(), vertices: m.vertices.clone(), triangles: m.triangles.clone(), meta: None, layer: None,
                }))
            };
            if before.is_none() && s.gem.is_none() { continue; }
            self.captives.retain(|c| c.id != s.id);
            let mark = before.as_ref().map(Mark::of).unwrap_or(Mark { faces: 0, min: s.bbox[0], max: s.bbox[1] });
            self.captives.push(Captive { id: s.id.clone(), before, center, carried: None, mark });
        }
    }

    /// Shape every object the cage holds. Returns new shapes and moves of stones, by id; what
    /// cannot be bent is named in the last list and set free.
    #[allow(clippy::type_complexity)]
    pub fn shape(&mut self) -> (Vec<(String, Geo)>, Vec<(String, [f64; 16])>, Vec<String>) {
        let (mut bent, mut carried, mut refused) = (Vec::new(), Vec::new(), Vec::new());
        let mut held = std::mem::take(&mut self.captives);
        for c in &mut held {
            match &c.before {
                None => {
                    let to = rigid_move(&|p| self.map(p), c.center);
                    let step = c.carried.and_then(|m| inverse(&m)).map_or(to, |b| compose(&to, &b));
                    c.carried = Some(to);
                    // A stone's own middle after the move, for the mark.
                    let at = apply(&to, c.center);
                    let half = scale(sub(c.mark.max, c.mark.min), 0.5);
                    c.mark = Mark { faces: 0, min: sub(at, half), max: add(at, half) };
                    carried.push((c.id.clone(), step));
                }
                Some(g) => {
                    let s = match g {
                        Geo::Mesh { name, vertices, triangles, .. } => Selected { name: name.clone(),
                            mesh: Some(SelectedMesh { vertices: vertices.clone(), triangles: triangles.clone() }), ..Default::default() },
                        g => Selected { kind: if matches!(g, Geo::Brep { .. }) { "brep" } else { "" }.into(), exact: Some(g.clone()), ..Default::default() },
                    };
                    match crate::cmd::deformed(&s, &|p| self.map(p)) {
                        Some(geo) => { c.mark = Mark::of(&geo); bent.push((c.id.clone(), geo)); }
                        None => refused.push(c.id.clone()),
                    }
                }
            }
        }
        held.retain(|c| !refused.contains(&c.id));
        self.captives = held;
        (bent, carried, refused)
    }

    /// Whether `s` is still as the cage left it.
    pub fn holds(c: &Captive, s: &Selected) -> bool {
        if c.before.is_none() {
            let (a, b) = (add(s.bbox[0], s.bbox[1]), add(c.mark.min, c.mark.max));
            return dist(a, b) < 4e-2;
        }
        let now = s.exact.as_ref().map(Mark::of).or_else(|| s.mesh.as_ref().map(|m| {
            Mark::of(&Geo::Mesh { name: String::new(), vertices: m.vertices.clone(), triangles: Vec::new(), meta: None, layer: None })
        }));
        now.is_some_and(|m| m.same(&c.mark))
    }
}

fn apply(m: &[f64; 16], p: Vec3) -> Vec3 {
    std::array::from_fn(|i| m[i * 4] * p[0] + m[i * 4 + 1] * p[1] + m[i * 4 + 2] * p[2] + m[i * 4 + 3])
}

fn compose(a: &[f64; 16], b: &[f64; 16]) -> [f64; 16] {
    std::array::from_fn(|k| (0..4).map(|j| a[k / 4 * 4 + j] * b[j * 4 + k % 4]).sum())
}

/// The inverse of a move that keeps shape and size.
fn inverse(m: &[f64; 16]) -> Option<[f64; 16]> {
    if m.iter().any(|v| !v.is_finite()) { return None; }
    let mut r = [0.0; 16];
    for i in 0..3 {
        for j in 0..3 { r[i * 4 + j] = m[j * 4 + i]; }
        r[i * 4 + 3] = -(0..3).map(|j| m[j * 4 + i] * m[j * 4 + 3]).sum::<f64>();
    }
    r[15] = 1.0;
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(count: [usize; 3], degree: [usize; 3], falloff: Option<f64>) -> Cage {
        Cage::new([-1.0, -2.0, 0.0], [[4.0, 0.0, 0.0], [0.0, 5.0, 0.0], [0.0, 0.0, 6.0]], count, degree, falloff)
    }

    #[test]
    fn an_untouched_cage_changes_nothing() {
        for (count, degree) in [([4, 4, 4], [3, 3, 3]), ([5, 3, 2], [3, 2, 1]), ([4, 4, 1], [3; 3]), ([6, 1, 1], [3; 3]), ([1, 4, 5], [2; 3])] {
            let c = cube(count, degree, None);
            for p in [[0.3, 0.4, 1.0], [-1.0, -2.0, 0.0], [3.0, 3.0, 6.0], [9.0, -8.0, 7.0]] {
                assert!(dist(c.map(p), p) < 1e-9, "{count:?} {p:?} {:?}", c.map(p));
            }
        }
    }

    #[test]
    fn corner_moves_and_the_object_read_back() {
        let mut c = cube([4, 4, 4], [3; 3], None);
        let k = c.index([3, 3, 3]);
        let Geo::Polyline { mut points, .. } = c.wire() else { panic!() };
        assert_eq!(c.read(&points).unwrap(), c);
        let at = points.iter().position(|p| dist(*p, c.now[k]) < 1e-9).unwrap();
        points[at] = add(points[at], [1.0, 2.0, 3.0]);
        c = c.read(&points).unwrap();
        assert!(dist(c.map([3.0, 3.0, 6.0]), [4.0, 5.0, 9.0]) < 1e-9);
        assert!(dist(c.map([-1.0, -2.0, 0.0]), [-1.0, -2.0, 0.0]) < 1e-9);
    }

    #[test]
    fn local_dies_out_and_a_line_turns_what_is_round_it() {
        let mut c = cube([2, 2, 2], [1; 3], Some(2.0));
        for p in &mut c.now { p[2] += 1.0; }
        assert!(dist(c.map([0.0, 0.0, 1.0]), [0.0, 0.0, 2.0]) < 1e-9);
        assert!(dist(c.map([0.0, 0.0, 9.0]), [0.0, 0.0, 9.0]) < 1e-9);
        assert!(dist(c.map([0.0, 0.0, 7.0]), [0.0, 0.0, 7.5]) < 1e-9);
        let mut l = Cage::new([0.0; 3], [[10.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [2, 1, 1], [1; 3], None);
        l.now[1] = [0.0, 10.0, 0.0];
        assert!(dist(l.map([5.0, 1.0, 2.0]), [-1.0, 5.0, 2.0]) < 1e-9, "{:?}", l.map([5.0, 1.0, 2.0]));
    }
}
