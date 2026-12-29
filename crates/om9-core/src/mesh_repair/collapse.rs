// SPDX-License-Identifier: LGPL-2.1-or-later
//! Quadric edge collapse of a triangle mesh, cheapest edge first from one priority queue, so a
//! mesh of hundreds of thousands of triangles takes seconds. Sharp edges and open rims carry
//! planes of their own, which keep them in place; a collapse that would pinch the surface or
//! turn a triangle over is refused, so a closed mesh stays closed.
use super::normal;
use crate::{Error, Result, geometry::Point3, transaction::Cancellation};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BinaryHeap},
};

/// How much more a rim or a sharp edge weighs than the faces beside it.
const EDGE_WEIGHT: f64 = 200.0;

fn sub(a: Point3, b: Point3) -> Point3 { std::array::from_fn(|i| a[i] - b[i]) }
fn dot(a: Point3, b: Point3) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn cross(a: Point3, b: Point3) -> Point3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Σ w (n·p + d)²: the upper triangle of A, then b = Σ w d n and c = Σ w d².
#[derive(Clone, Copy, Default)]
struct Form([f64; 10]);

impl Form {
    fn plane(n: Point3, d: f64, w: f64) -> Self {
        Self([n[0] * n[0], n[0] * n[1], n[0] * n[2], n[1] * n[1], n[1] * n[2], n[2] * n[2], n[0] * d, n[1] * d, n[2] * d, d * d].map(|v| v * w))
    }
    fn add(&mut self, other: &Self) { for (a, b) in self.0.iter_mut().zip(&other.0) { *a += b; } }
    fn at(&self, p: Point3) -> f64 {
        let q = &self.0;
        (q[0] * p[0] * p[0] + q[3] * p[1] * p[1] + q[5] * p[2] * p[2]
            + 2.0 * (q[1] * p[0] * p[1] + q[2] * p[0] * p[2] + q[4] * p[1] * p[2] + q[6] * p[0] + q[7] * p[1] + q[8] * p[2])
            + q[9]).max(0.0)
    }
    /// The cheapest place, when the planes fix one.
    fn best(&self) -> Option<Point3> {
        let q = &self.0;
        let rows = [[q[0], q[1], q[2]], [q[1], q[3], q[4]], [q[2], q[4], q[5]]];
        let det = dot(rows[0], cross(rows[1], rows[2]));
        let size = (q[0] + q[3] + q[5]).powi(3);
        if det.abs() <= 1e-6 * size { return None; }
        let b = [-q[6], -q[7], -q[8]];
        let (x, y, z) = (cross(rows[1], rows[2]), cross(rows[2], rows[0]), cross(rows[0], rows[1]));
        Some(std::array::from_fn(|i| (b[0] * x[i] + b[1] * y[i] + b[2] * z[i]) / det))
    }
}

struct Candidate { cost: f64, a: u32, b: u32, stamp: [u32; 2], at: Point3 }
impl PartialEq for Candidate { fn eq(&self, o: &Self) -> bool { self.cmp(o) == Ordering::Equal } }
impl Eq for Candidate {}
impl PartialOrd for Candidate { fn partial_cmp(&self, o: &Self) -> Option<Ordering> { Some(self.cmp(o)) } }
impl Ord for Candidate {
    fn cmp(&self, o: &Self) -> Ordering {
        o.cost.total_cmp(&self.cost).then_with(|| (o.a, o.b).cmp(&(self.a, self.b)))
    }
}

struct State {
    points: Vec<Point3>,
    faces: Vec<[u32; 3]>,
    alive: Vec<bool>,
    round: Vec<Vec<u32>>,
    forms: Vec<Form>,
    stamp: Vec<u32>,
}

impl State {
    fn neighbours(&self, v: u32) -> Vec<u32> {
        let mut out: Vec<u32> = self.round[v as usize].iter()
            .flat_map(|f| self.faces[*f as usize]).filter(|x| *x != v).collect();
        out.sort_unstable();
        out.dedup();
        out
    }
    fn shared(&self, a: u32, b: u32) -> usize {
        self.round[a as usize].iter().filter(|f| self.faces[**f as usize].contains(&b)).count()
    }
    fn rim(&self, v: u32) -> bool { self.neighbours(v).iter().any(|n| self.shared(v, *n) == 1) }
    fn candidate(&self, a: u32, b: u32) -> Candidate {
        let (a, b) = (a.min(b), a.max(b));
        let mut form = self.forms[a as usize];
        form.add(&self.forms[b as usize]);
        let (p, q) = (self.points[a as usize], self.points[b as usize]);
        let middle: Point3 = std::array::from_fn(|i| (p[i] + q[i]) / 2.0);
        let length = dot(sub(p, q), sub(p, q));
        let best = form.best().filter(|x| dot(sub(*x, middle), sub(*x, middle)) <= 4.0 * length);
        let mut at = middle;
        let mut cost = form.at(middle);
        for x in best.into_iter().chain([p, q]) {
            let c = form.at(x);
            if c < cost { (at, cost) = (x, c); }
        }
        // On flat ground every edge is free: take the short ones first, for even triangles.
        Candidate { cost: cost + 1e-9 * length * length, a, b, stamp: [self.stamp[a as usize], self.stamp[b as usize]], at }
    }
    /// Whether the edge can go: the surface stays one sheet and no triangle turns over.
    fn allowed(&self, c: &Candidate) -> bool {
        let shared = self.shared(c.a, c.b);
        if shared == 0 || shared > 2 { return false; }
        let (na, nb) = (self.neighbours(c.a), self.neighbours(c.b));
        let common = na.iter().filter(|x| nb.binary_search(x).is_ok()).count();
        if common != shared { return false; }
        if shared == 2 && (na.len() + nb.len() <= 6 + common - 2 || (self.rim(c.a) && self.rim(c.b))) { return false; }
        for (v, other) in [(c.a, c.b), (c.b, c.a)] {
            for f in &self.round[v as usize] {
                let face = self.faces[*f as usize];
                if face.contains(&other) { continue; }
                let old = face.map(|i| self.points[i as usize]);
                let new = face.map(|i| if i == v { c.at } else { self.points[i as usize] });
                let n0 = cross(sub(old[1], old[0]), sub(old[2], old[0]));
                let n1 = cross(sub(new[1], new[0]), sub(new[2], new[0]));
                let (l0, l1) = (dot(n0, n0).sqrt(), dot(n1, n1).sqrt());
                let longest = (0..3).map(|i| { let d = sub(new[(i + 1) % 3], new[i]); dot(d, d) }).fold(0.0, f64::max);
                if l1 <= 1e-3 * longest || dot(n0, n1) < 0.3 * l0 * l1 { return false; }
            }
        }
        true
    }
}

pub(super) fn collapse(points: &[Point3], faces: &[Vec<u32>], target: usize, feature_deg: f64, cancel: &Cancellation)
    -> Result<(Vec<Point3>, Vec<Vec<u32>>)> {
    let centre: Point3 = std::array::from_fn(|i| points.iter().map(|p| p[i]).sum::<f64>() / points.len().max(1) as f64);
    let mut s = State {
        points: points.iter().map(|p| sub(*p, centre)).collect(),
        faces: faces.iter().map(|f| [f[0], f[1], f[2]]).collect(),
        alive: vec![true; faces.len()],
        round: vec![Vec::new(); points.len()],
        forms: vec![Form::default(); points.len()],
        stamp: vec![0; points.len()],
    };
    let mut edges = BTreeMap::<(u32, u32), Vec<u32>>::new();
    let mut normals = Vec::with_capacity(faces.len());
    for (i, f) in s.faces.iter().enumerate() {
        let p = f.map(|v| s.points[v as usize]);
        let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        let area = dot(n, n).sqrt();
        let n = if area > 0.0 { n.map(|v| v / area) } else { [0.0; 3] };
        let form = Form::plane(n, -dot(n, p[0]), area);
        for k in 0..3 {
            s.forms[f[k] as usize].add(&form);
            s.round[f[k] as usize].push(i as u32);
            let (a, b) = (f[k], f[(k + 1) % 3]);
            edges.entry((a.min(b), a.max(b))).or_default().push(i as u32);
        }
        normals.push((n, area));
    }
    let sharp = feature_deg.to_radians().cos();
    for (&(a, b), sides) in &edges {
        if sides.len() == 2 && dot(normals[sides[0] as usize].0, normals[sides[1] as usize].0) >= sharp { continue; }
        let (p, q) = (s.points[a as usize], s.points[b as usize]);
        let along = sub(q, p);
        let length = dot(along, along);
        for f in sides {
            // The plane through the edge, across this face.
            let wall = cross(along, normals[*f as usize].0);
            let size = dot(wall, wall).sqrt();
            if size <= 0.0 { continue; }
            let wall = wall.map(|v| v / size);
            let form = Form::plane(wall, -dot(wall, p), EDGE_WEIGHT * length);
            s.forms[a as usize].add(&form);
            s.forms[b as usize].add(&form);
        }
    }
    let mut queue: BinaryHeap<Candidate> = edges.keys().map(|&(a, b)| s.candidate(a, b)).collect();
    let mut count = faces.len();
    let mut steps = 0usize;
    while count > target {
        let Some(c) = queue.pop() else { break };
        steps += 1;
        if steps % 1024 == 0 && cancel.is_canceled() { return Err(Error::Canceled); }
        if c.stamp != [s.stamp[c.a as usize], s.stamp[c.b as usize]] || !s.allowed(&c) { continue; }
        let gone: Vec<u32> = s.round[c.a as usize].iter().copied().filter(|f| s.faces[*f as usize].contains(&c.b)).collect();
        for f in gone {
            s.alive[f as usize] = false;
            count -= 1;
            for v in s.faces[f as usize] { s.round[v as usize].retain(|x| *x != f); }
        }
        for f in std::mem::take(&mut s.round[c.b as usize]) {
            for v in &mut s.faces[f as usize] { if *v == c.b { *v = c.a; } }
            s.round[c.a as usize].push(f);
        }
        let other = s.forms[c.b as usize];
        s.forms[c.a as usize].add(&other);
        s.points[c.a as usize] = c.at;
        s.stamp[c.a as usize] += 1;
        s.stamp[c.b as usize] = u32::MAX;
        for n in s.neighbours(c.a) { queue.push(s.candidate(c.a, n)); }
    }
    let points: Vec<Point3> = s.points.iter().map(|p| std::array::from_fn(|i| p[i] + centre[i])).collect();
    let faces: Vec<Vec<u32>> = s.faces.iter().zip(&s.alive).filter(|(_, alive)| **alive).map(|(f, _)| f.to_vec()).collect();
    if faces.iter().any(|f| normal(&points, f).is_none()) && faces.len() == s.faces.len() {
        return Err(Error::Invalid("mesh with empty faces"));
    }
    Ok((points, faces))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box of `n` × `n` squares a side, welded.
    fn block(n: usize, size: f64) -> (Vec<Point3>, Vec<Vec<u32>>) {
        let mut index = BTreeMap::new();
        let mut points = Vec::new();
        let mut faces = Vec::new();
        for axis in 0..3 {
            for side in [0usize, n] {
                let mut id = |i: usize, j: usize| {
                    let mut k = [0usize; 3];
                    (k[axis], k[(axis + 1) % 3], k[(axis + 2) % 3]) = (side, i, j);
                    *index.entry(k).or_insert_with(|| { points.push(k.map(|v| v as f64 * size / n as f64)); points.len() as u32 - 1 })
                };
                for i in 0..n { for j in 0..n {
                    let q = [id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1)];
                    let q = if side == 0 { [q[0], q[3], q[2], q[1]] } else { q };
                    faces.push(vec![q[0], q[1], q[2]]);
                    faces.push(vec![q[0], q[2], q[3]]);
                } }
            }
        }
        (points, faces)
    }
    fn volume(points: &[Point3], faces: &[Vec<u32>]) -> f64 {
        faces.iter().map(|f| { let p = [0, 1, 2].map(|i| points[f[i] as usize]); dot(p[0], cross(p[1], p[2])) / 6.0 }).sum()
    }
    fn closed(faces: &[Vec<u32>]) -> bool {
        let mut n = BTreeMap::<(u32, u32), i32>::new();
        for f in faces { for k in 0..3 { let (a, b) = (f[k], f[(k + 1) % 3]); *n.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 }; } }
        n.values().all(|v| *v == 0)
    }

    #[test]
    fn a_box_falls_to_twelve_triangles_and_a_ball_keeps_its_size() {
        let (p, f) = block(24, 4.0);
        let (q, g) = collapse(&p, &f, 12, 30.0, &Cancellation::default()).unwrap();
        assert_eq!(g.len(), 12);
        assert!(closed(&g) && (volume(&q, &g) - 64.0).abs() < 1e-6, "{}", volume(&q, &g));
        let ball: Vec<Point3> = p.iter().map(|v| {
            let d = v.map(|x| x - 2.0);
            let l = dot(d, d).sqrt();
            d.map(|x| 5.0 * x / l + 100.0)
        }).collect();
        let (q, g) = collapse(&ball, &f, f.len() / 4, 30.0, &Cancellation::default()).unwrap();
        assert!(closed(&g) && g.len() <= f.len() / 4);
        for v in g.iter().flatten() {
            let d = q[*v as usize].map(|x| x - 100.0);
            assert!((dot(d, d).sqrt() - 5.0).abs() < 0.02);
        }
    }
}
