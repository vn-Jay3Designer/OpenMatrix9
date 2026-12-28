// SPDX-License-Identifier: LGPL-2.1-or-later
//! The shape of a body pressed onto a plane (Project to CPlane, Set Points): one flat face
//! bounded by what is outermost, with the holes one can look through, instead of its faces
//! lying folded over each other. A sphere becomes a disc, a torus a ring, a cone its base.
//!
//! The boundary can only run along the pressed edges of the faces and along their folds (where
//! the pressed face turns over: the silhouette). Edges stay the exact curves they are, folds
//! are found on the surface and fitted (a round one becomes an exact circle). The curves are
//! cut where they meet, and a piece belongs to the boundary when the body covers one side of
//! it only.
use crate::exact::Nc;
use crate::nurbs::Srf;
use om9_addon_abi::session::{Geo, Vec3, add, cross, dist, dot, norm, scale, sub, unit};

type P2 = [f64; 2];
type Uv = (f64, f64);

fn sub2(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}
fn cross2(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn len2(a: P2) -> f64 {
    a[0].hypot(a[1])
}
fn lerp2(a: P2, b: P2, t: f64) -> P2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// The plane pressed onto.
struct Flat {
    o: Vec3,
    x: Vec3,
    y: Vec3,
}

impl Flat {
    /// The plane through points that all lie in one; `None` when they lie on a line.
    fn of(pts: &[Vec3]) -> Option<Flat> {
        let o = *pts.first()?;
        let far = |f: &dyn Fn(Vec3) -> f64| pts.iter().copied().max_by(|a, b| f(*a).total_cmp(&f(*b)));
        let a = far(&|p| dist(p, o))?;
        let x = unit(sub(a, o));
        let n = far(&|p| norm(cross(x, sub(p, o)))).map(|p| cross(x, sub(p, o)))?;
        let size = dist(a, o);
        if size < 1e-9 || norm(n) < 1e-7 * size {
            return None;
        }
        // The world direction it is nearest to, so equal bodies give equal faces.
        let mut n = unit(n);
        if n.iter().copied().max_by(|a, b| a.abs().total_cmp(&b.abs()))? < 0.0 {
            n = scale(n, -1.0);
        }
        let x = unit(cross(if n[2].abs() > 0.9 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] }, n));
        Some(Flat { o, x, y: cross(n, x) })
    }
    fn at(&self, p: Vec3) -> P2 {
        let d = sub(p, self.o);
        [dot(d, self.x), dot(d, self.y)]
    }
    fn point(&self, p: P2) -> Vec3 {
        add(self.o, add(scale(self.x, p[0]), scale(self.y, p[1])))
    }
}

/// A curve in the plane, with a polyline along it to search on.
struct Edge {
    c: Nc,
    t: Vec<f64>,
    p: Vec<P2>,
}

impl Edge {
    fn of(c: Nc, flat: &Flat) -> Edge {
        let mut knots: Vec<f64> = c.knots.clone();
        knots.dedup_by(|a, b| *a - *b < 1e-12);
        let per = if c.degree == 1 { 1 } else { (256 / knots.len()).max(4) };
        let mut t = vec![knots[0]];
        for w in knots.windows(2) {
            t.extend((1..=per).map(|i| w[0] + (w[1] - w[0]) * i as f64 / per as f64));
        }
        let p = t.iter().map(|&t| flat.at(c.eval(t))).collect();
        Edge { c, t, p }
    }
    fn at(&self, t: f64, flat: &Flat) -> P2 {
        flat.at(self.c.eval(t))
    }
    /// Direction at `t` (not a unit vector).
    fn along(&self, t: f64, flat: &Flat) -> P2 {
        let h = 1e-6;
        let (a, b) = ((t - h).max(0.0), (t + h).min(1.0));
        let d = sub2(self.at(b, flat), self.at(a, flat));
        [d[0] / (b - a), d[1] / (b - a)]
    }
    fn len(&self) -> f64 {
        self.p.windows(2).map(|w| len2(sub2(w[1], w[0]))).sum()
    }
    fn closed(&self) -> bool {
        self.c.closed(1e-6)
    }
    /// The parameter nearest to `q` and how far it is.
    fn nearest(&self, q: P2, flat: &Flat) -> (f64, f64) {
        let mut best = (0.0, f64::MAX);
        for (w, t) in self.p.windows(2).zip(self.t.windows(2)) {
            let d = sub2(w[1], w[0]);
            let l = d[0] * d[0] + d[1] * d[1];
            let e = sub2(q, w[0]);
            let k = if l > 0.0 { ((e[0] * d[0] + e[1] * d[1]) / l).clamp(0.0, 1.0) } else { 0.0 };
            let far = len2(sub2(q, lerp2(w[0], w[1], k)));
            if far < best.1 {
                best = (t[0] + (t[1] - t[0]) * k, far);
            }
        }
        let mut t = best.0;
        for _ in 0..4 {
            let (d, e) = (self.along(t, flat), sub2(q, self.at(t, flat)));
            let l = d[0] * d[0] + d[1] * d[1];
            if l <= 0.0 {
                break;
            }
            t = (t + (e[0] * d[0] + e[1] * d[1]) / l).clamp(0.0, 1.0);
        }
        let far = len2(sub2(q, self.at(t, flat)));
        if far <= best.1 { (t, far) } else { best }
    }
}

/// A face as it lies pressed.
struct Pressed<'a> {
    srf: Srf<'a>,
    f: &'a dyn Fn(Vec3) -> Vec3,
    flat: &'a Flat,
    /// A flat face: its loops in the plane, which are all there is to know.
    polygon: Option<Vec<Vec<P2>>>,
    /// Trim edges in the parameters (kept side on the left), without those along its sides.
    trims: Vec<[P2; 2]>,
    wraps: [bool; 2],
    grid: [usize; 2],
    points: Vec<P2>,
    bbox: [P2; 2],
}

impl<'a> Pressed<'a> {
    fn of(face: &'a Geo, edges: &[Vec<Nc>], f: &'a dyn Fn(Vec3) -> Vec3, flat: &'a Flat) -> Option<Pressed<'a>> {
        let (surface, trimmed) = match face {
            Geo::Trimmed { surface, loops, .. } => (&**surface, !loops.is_empty()),
            _ => (face, false),
        };
        let srf = Srf::of(surface)?;
        let grid = [0, 1].map(|d| {
            let mut k = srf.knots[d].to_vec();
            k.dedup();
            // Odd, so that a fold half way across does not run along the grid.
            (if srf.degree[d] == 1 { 2 * (k.len() - 1) } else { (k.len() * srf.degree[d] * 3).max(24) }).min(128) | 1
        });
        let mut s = Pressed { srf, f, flat, polygon: None, trims: Vec::new(), wraps: [false; 2], grid, points: Vec::new(), bbox: [[f64::MAX; 2], [f64::MIN; 2]] };
        for i in 0..=grid[0] {
            for j in 0..=grid[1] {
                let p = s.at(i as f64 / grid[0] as f64, j as f64 / grid[1] as f64);
                s.points.push(p);
                s.bbox = [[s.bbox[0][0].min(p[0]), s.bbox[0][1].min(p[1])], [s.bbox[1][0].max(p[0]), s.bbox[1][1].max(p[1])]];
            }
        }
        if trimmed {
            if crate::ribbon::plane_of(&[Nc { degree: 1, points: srf.points.iter().map(|p| [p[0], p[1], p[2], 1.0]).collect(), knots: Vec::new() }]).is_some() {
                s.polygon = Some(edges.iter().map(|l| {
                    l.iter().flat_map(|c| {
                        let mut p = Edge::of(Nc { points: c.points.iter().map(|q| pressed_pole(q, f)).collect(), ..c.clone() }, flat).p;
                        p.pop();
                        p
                    }).collect()
                }).collect());
            } else {
                s.read_trims(edges)?;
            }
        }
        Some(s)
    }

    fn at(&self, s: f64, t: f64) -> P2 {
        self.flat.at((self.f)(self.srf.at_st(s, t)))
    }

    /// Derivatives along s and t at a place.
    fn slopes(&self, s: f64, t: f64) -> [P2; 2] {
        const H: f64 = 1e-5;
        let one = |x: f64, at: &dyn Fn(f64) -> P2| {
            if x >= H && x <= 1.0 - H {
                let d = sub2(at(x + H), at(x - H));
                return [d[0] / (2.0 * H), d[1] / (2.0 * H)];
            }
            // At a side, as exact as inside: two folds that meet over a seam end in one point.
            let h = if x < H { H } else { -H };
            let (a, b, c) = (at(x), at(x + h), at(x + 2.0 * h));
            [0, 1].map(|d| (4.0 * b[d] - 3.0 * a[d] - c[d]) / (2.0 * h))
        };
        [one(s, &|s| self.at(s, t)), one(t, &|t| self.at(s, t))]
    }

    /// Which way up the face lies there: > 0, < 0, or 0 where it stands on edge.
    fn side(&self, s: f64, t: f64) -> f64 {
        let [a, b] = self.slopes(s, t);
        cross2(a, b)
    }

    /// The trim loops in the surface's parameters.
    fn read_trims(&mut self, loops: &[Vec<Nc>]) -> Option<()> {
        let s = self.srf;
        for d in 0..2 {
            let at = |x: f64, y: f64| if d == 0 { s.at_st(x, y) } else { s.at_st(y, x) };
            self.wraps[d] = (0..=8).all(|i| dist(at(0.0, i as f64 / 8.0), at(1.0, i as f64 / 8.0)) < 1e-6);
        }
        for (nth, ring) in loops.iter().enumerate() {
            let mut segs: Vec<[P2; 2]> = Vec::new();
            let (mut turn, mut area) = ([0.0; 2], 0.0);
            let mut all: Option<P2> = None;
            for c in ring {
                let n = 256.max(c.points.len() - 1);
                let mut prev: Option<P2> = None;
                let mut uv: Vec<P2> = Vec::with_capacity(n + 1);
                for i in 0..=n {
                    let p = c.eval(i as f64 / n as f64);
                    let mut q = prev.map(|q| self.foot(p, (q[0].rem_euclid(1.0), q[1].rem_euclid(1.0)))).filter(|q| q.1 < 1e-3).map(|q| q.0);
                    if q.is_none() {
                        q = Some(s.closest_st(p)).map(|(a, b)| self.foot(p, (a, b)).0);
                    }
                    let q = q?;
                    let mut q = [q.0, q.1];
                    if let Some(prev) = prev {
                        for d in 0..2 {
                            if self.wraps[d] {
                                q[d] += (prev[d] - q[d]).round();
                            }
                        }
                    }
                    prev = Some(q);
                    uv.push(q);
                }
                // Along a side of the surface (or its seam): the domain ends there anyway.
                let on_side = (0..2).any(|d| uv.iter().filter(|q| (q[d] - q[d].round()).abs() < 1e-6).count() * 10 >= uv.len() * 9);
                // The loop's own turn round the surface, whatever its pieces start from.
                let base = all.map_or([0.0; 2], |e| [0, 1].map(|d| if self.wraps[d] { (e[d] - uv[0][d]).round() } else { 0.0 }));
                for w in uv.windows(2) {
                    let (a, b) = ([w[0][0] + base[0], w[0][1] + base[1]], [w[1][0] + base[0], w[1][1] + base[1]]);
                    turn = [turn[0] + b[0] - a[0], turn[1] + b[1] - a[1]];
                    area += cross2(a, b) / 2.0;
                }
                all = uv.last().map(|q| [q[0] + base[0], q[1] + base[1]]);
                if !on_side {
                    segs.extend(uv.windows(2).map(|w| [w[0], w[1]]));
                }
            }
            // A loop that does not go round the surface says itself which way it runs.
            if turn[0].abs() < 0.5 && turn[1].abs() < 0.5 && (area > 0.0) != (nth == 0) {
                segs.iter_mut().for_each(|s| s.swap(0, 1));
            }
            self.trims.extend(segs);
        }
        Some(())
    }

    /// The place on the (unpressed) surface nearest to `p`, from a guess, and its distance.
    fn foot(&self, p: Vec3, from: Uv) -> (Uv, f64) {
        let s = self.srf;
        let (mut a, mut b) = from;
        let h = 1e-5;
        for _ in 0..12 {
            let e = sub(p, s.at_st(a, b));
            let (a0, a1, b0, b1) = ((a - h).max(0.0), (a + h).min(1.0), (b - h).max(0.0), (b + h).min(1.0));
            let da = scale(sub(s.at_st(a1, b), s.at_st(a0, b)), 1.0 / (a1 - a0));
            let db = scale(sub(s.at_st(a, b1), s.at_st(a, b0)), 1.0 / (b1 - b0));
            let (aa, ab, bb) = (dot(da, da) + 1e-18, dot(da, db), dot(db, db) + 1e-18);
            let det = aa * bb - ab * ab;
            if det <= 1e-14 * aa * bb {
                break;
            }
            let (ea, eb) = (dot(e, da), dot(e, db));
            let (na, nb) = (a + (ea * bb - eb * ab) / det, b + (eb * aa - ea * ab) / det);
            let wrap = |x: f64, d: usize| if self.wraps[d] { x - x.floor() } else { x.clamp(0.0, 1.0) };
            let (na, nb) = (wrap(na, 0), wrap(nb, 1));
            let step = (na - a).abs().max((nb - b).abs());
            (a, b) = (na, nb);
            if step < 1e-12 {
                break;
            }
        }
        ((a, b), dist(p, s.at_st(a, b)))
    }

    /// Whether the face is there at a place of its surface (inside its trims).
    fn kept(&self, s: f64, t: f64) -> bool {
        if self.trims.is_empty() {
            return true;
        }
        // The nearest trim edge met when going along t (or s) says it: the kept side is left.
        for d in [1, 0] {
            let (x, y) = if d == 1 { (s, t) } else { (t, s) };
            let mut best: Option<(f64, bool)> = None;
            for w in &self.trims {
                let (a, b) = ([w[0][1 - d], w[0][d]], [w[1][1 - d], w[1][d]]);
                let turns = |wraps: bool| if wraps { -1..=1 } else { 0..=0 };
                for i in turns(self.wraps[1 - d]) {
                    let x = x + i as f64;
                    if (a[0] > x) == (b[0] > x) {
                        continue;
                    }
                    let at = a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0]);
                    for j in turns(self.wraps[d]) {
                        let up = at - j as f64 - y;
                        // Only what is on the surface as it is cut open at its seam.
                        if !(-1e-9..=1.0 + 1e-9).contains(&(up + y)) || best.is_some_and(|b| b.0 <= up.abs()) {
                            continue;
                        }
                        // Left of a→b, seen in (s, t).
                        let right_to_left = b[0] < a[0];
                        let left = (up > 0.0) == right_to_left;
                        best = Some((up.abs(), if d == 1 { left } else { !left }));
                    }
                }
            }
            if let Some((_, inside)) = best {
                return inside;
            }
        }
        true
    }

    /// Whether the pressed face covers `q`.
    fn covers(&self, q: P2, tol: f64) -> bool {
        // The face bulges a little past its grid points.
        let [lo, hi] = self.bbox;
        let more = 0.05 * len2(sub2(hi, lo)) + tol;
        if (0..2).any(|d| q[d] < lo[d] - more || q[d] > hi[d] + more) {
            return false;
        }
        if let Some(loops) = &self.polygon {
            return loops.iter().filter(|l| inside(l, q)).count() % 2 == 1;
        }
        let [n, m] = self.grid;
        for i in 0..n {
            for j in 0..m {
                let c = [(i, j), (i + 1, j), (i, j + 1), (i + 1, j + 1)].map(|(i, j)| self.points[i * (m + 1) + j]);
                let reach = |d: usize| {
                    let (a, b) = c.iter().fold((f64::MAX, f64::MIN), |r, p| (r.0.min(p[d]), r.1.max(p[d])));
                    (a, b)
                };
                let (x, y) = (reach(0), reach(1));
                let more = 0.15 * (x.1 - x.0).max(y.1 - y.0) + tol;
                if q[0] < x.0 - more || q[0] > x.1 + more || q[1] < y.0 - more || q[1] > y.1 + more {
                    continue;
                }
                // A fold may run right through the middle, where no step leads off it.
                for (di, dj) in [(0.5, 0.5), (0.2, 0.3), (0.8, 0.7)] {
                    if let Some((s, t)) = self.solve(q, ((i as f64 + di) / n as f64, (j as f64 + dj) / m as f64), tol)
                        && self.kept(s, t)
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// The place that is pressed to `q`, near a guess.
    fn solve(&self, q: P2, from: Uv, tol: f64) -> Option<Uv> {
        let (mut s, mut t) = from;
        // Farther off, another cell finds it.
        let far = [0, 1].map(|d| 3.0 / self.grid[d] as f64);
        let mut e = sub2(q, self.at(s, t));
        for _ in 0..30 {
            if len2(e) < 1e-3 * tol {
                return Some((s, t));
            }
            let [a, b] = self.slopes(s, t);
            // Levenberg: steps stay sound near a fold.
            let mu = 1e-9 * (a[0] * a[0] + a[1] * a[1] + b[0] * b[0] + b[1] * b[1]);
            let (aa, ab, bb) = (a[0] * a[0] + a[1] * a[1] + mu, a[0] * b[0] + a[1] * b[1], b[0] * b[0] + b[1] * b[1] + mu);
            let det = aa * bb - ab * ab;
            if det <= 0.0 {
                return None;
            }
            let (ea, eb) = (e[0] * a[0] + e[1] * a[1], e[0] * b[0] + e[1] * b[1]);
            let (ds, dt) = ((ea * bb - eb * ab) / det, (eb * aa - ea * ab) / det);
            let mut k = (0.2 / ds.abs().max(dt.abs()).max(1e-300)).min(1.0);
            loop {
                let (ns, nt) = ((s + ds * k).clamp(0.0, 1.0), (t + dt * k).clamp(0.0, 1.0));
                let ne = sub2(q, self.at(ns, nt));
                if len2(ne) < len2(e) {
                    (s, t, e) = (ns, nt, ne);
                    if (s - from.0).abs() > far[0] || (t - from.1).abs() > far[1] {
                        return None;
                    }
                    break;
                }
                k *= 0.5;
                if k < 1e-3 {
                    return (len2(e) < 0.01 * tol).then_some((s, t));
                }
            }
        }
        (len2(e) < 0.01 * tol).then_some((s, t))
    }

    /// The folds of the pressed face inside its trims, as runs of places along them.
    fn folds(&self) -> Vec<Vec<Uv>> {
        if self.polygon.is_some() {
            return Vec::new();
        }
        let [n, m] = self.grid;
        let place = |i: usize, j: usize| (i as f64 / n as f64, j as f64 / m as f64);
        let raw: Vec<f64> = (0..=n).flat_map(|i| (0..=m).map(move |j| (i, j))).map(|(i, j)| { let (s, t) = place(i, j); self.side(s, t) }).collect();
        let most = raw.iter().fold(0.0f64, |a, b| a.max(b.abs()));
        if most <= 0.0 {
            return Vec::new();
        }
        let mut sign: Vec<i8> = raw.iter().map(|v| if v.abs() < 1e-7 * most { 0 } else if *v > 0.0 { 1 } else { -1 }).collect();
        if !(sign.contains(&1) && sign.contains(&-1)) {
            return Vec::new();
        }
        // Where the face stands on edge it goes with its neighbour.
        while sign.contains(&0) {
            let old = sign.clone();
            for i in 0..=n {
                for j in 0..=m {
                    let k = i * (m + 1) + j;
                    if old[k] == 0 {
                        let near = [(i > 0).then(|| k - m - 1), (i < n).then(|| k + m + 1), (j > 0).then(|| k - 1), (j < m).then(|| k + 1)];
                        sign[k] = near.into_iter().flatten().map(|k| old[k]).find(|v| *v != 0).unwrap_or(0);
                    }
                }
            }
        }
        // Marching squares: the crossing on each grid side, joined inside each cell.
        let mut on: std::collections::HashMap<(usize, usize), Uv> = Default::default();
        let mut next: std::collections::HashMap<(usize, usize), Vec<(usize, usize)>> = Default::default();
        let node = |i: usize, j: usize| i * (m + 1) + j;
        for i in 0..n {
            for j in 0..m {
                let c = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
                let mut cut = Vec::new();
                for k in 0..4 {
                    let (a, b) = (c[k], c[(k + 1) % 4]);
                    let (na, nb) = (node(a.0, a.1), node(b.0, b.1));
                    if sign[na] != sign[nb] {
                        let key = (na.min(nb), na.max(nb));
                        on.entry(key).or_insert_with(|| self.fold_between(place(a.0, a.1), place(b.0, b.1), sign[na]));
                        cut.push(key);
                    }
                }
                for w in cut.chunks_exact(2) {
                    next.entry(w[0]).or_default().push(w[1]);
                    next.entry(w[1]).or_default().push(w[0]);
                }
            }
        }
        let poles: Vec<(usize, f64)> = [(0, 0.0), (0, 1.0), (1, 0.0), (1, 1.0)].into_iter().filter(|(d, x)| {
            let at = |k: usize| if *d == 0 { self.srf.at_st(*x, k as f64 / 7.0) } else { self.srf.at_st(k as f64 / 7.0, *x) };
            (1..=7).all(|k| dist(at(k), at(0)) < 1e-7)
        }).collect();
        let mut runs = Vec::new();
        let mut left: std::collections::BTreeSet<(usize, usize)> = on.keys().copied().collect();
        while !left.is_empty() {
            // From an end when there is one.
            let start = left.iter().copied().find(|k| next[k].iter().filter(|x| left.contains(x)).count() == 1).or_else(|| left.first().copied());
            let Some(start) = start else { break };
            let mut run = vec![start];
            left.remove(&start);
            while let Some(k) = next[run.last().unwrap()].iter().copied().find(|k| left.contains(k)) {
                left.remove(&k);
                run.push(k);
            }
            let ring = run.len() > 2 && next[&start].contains(run.last().unwrap());
            let mut run: Vec<Uv> = run.into_iter().map(|k| on[&k]).collect();
            if ring {
                run.push(run[0]);
            }
            // In a pole every place along the side is the same point: come straight into it.
            let n = run.len();
            for (end, by) in [(0, 1), (n - 1, n.saturating_sub(2))] {
                for (d, x) in poles.iter().copied() {
                    if n > 1 && d == 0 && (run[end].0 - x).abs() < 1e-9 {
                        run[end].1 = run[by].1;
                    } else if n > 1 && d == 1 && (run[end].1 - x).abs() < 1e-9 {
                        run[end].0 = run[by].0;
                    }
                }
            }
            runs.extend(self.within_trims(run));
        }
        runs
    }

    /// Where the pressed face turns over between two places.
    fn fold_between(&self, a: Uv, b: Uv, sign_a: i8) -> Uv {
        let at = |k: f64| (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..40 {
            let mid = (lo + hi) / 2.0;
            let (s, t) = at(mid);
            if (self.side(s, t) > 0.0) == (sign_a > 0) { lo = mid } else { hi = mid }
        }
        at((lo + hi) / 2.0)
    }

    /// The parts of a fold that are on the face, cut where it leaves it.
    fn within_trims(&self, run: Vec<Uv>) -> Vec<Vec<Uv>> {
        if self.trims.is_empty() {
            return vec![run];
        }
        let ok = |p: Uv| self.kept(p.0, p.1);
        let mut out = vec![Vec::new()];
        for w in run.windows(2) {
            let (a, b) = (ok(w[0]), ok(w[1]));
            if a {
                out.last_mut().unwrap().push(w[0]);
            }
            if a != b {
                let (mut lo, mut hi) = (0.0, 1.0);
                let at = |k: f64| (w[0].0 + (w[1].0 - w[0].0) * k, w[0].1 + (w[1].1 - w[0].1) * k);
                for _ in 0..40 {
                    let mid = (lo + hi) / 2.0;
                    if ok(at(mid)) == a { lo = mid } else { hi = mid }
                }
                out.last_mut().unwrap().push(at((lo + hi) / 2.0));
                if a {
                    out.push(Vec::new());
                }
            }
        }
        if let Some(&p) = run.last().filter(|p| ok(**p)) {
            out.last_mut().unwrap().push(p);
        }
        // A closed fold that starts on the face is one run across its start.
        let whole = out.len() == 1;
        if !whole && run.first() == run.last() && ok(run[0]) && let Some(tail) = out.pop() {
            let head = std::mem::take(&mut out[0]);
            out[0] = tail.into_iter().chain(head.into_iter().skip(1)).collect();
        }
        out.retain(|r| r.len() > 1);
        out
    }

    /// A fold as curves in the plane, end to end: its straight and round stretches as exact
    /// lines and arcs, the rest fitted between its corners.
    fn fold_curves(&self, run: &[Uv]) -> Vec<Nc> {
        const N: usize = 384;
        const LEAST: usize = 16;
        let p: Vec<P2> = run.iter().map(|q| self.at(q.0, q.1)).collect();
        let mut at = vec![0.0];
        for w in p.windows(2) {
            at.push(at.last().unwrap() + len2(sub2(w[1], w[0])));
        }
        let total = at[at.len() - 1];
        if total < 1e-6 {
            return Vec::new();
        }
        // The place `want` along it, put back on the fold across the line between two found ones.
        let place = |want: f64| -> P2 {
            let k = at.partition_point(|a| *a <= want).clamp(1, at.len() - 1);
            let f = ((want - at[k - 1]) / (at[k] - at[k - 1]).max(1e-300)).clamp(0.0, 1.0);
            let (a, b) = (run[k - 1], run[k]);
            let q = if f <= 0.0 { a } else if f >= 1.0 { b } else { self.onto_fold((a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f), a, b) };
            self.at(q.0, q.1)
        };
        let mut x: Vec<f64> = (0..=N).map(|i| total * i as f64 / N as f64).collect();
        let mut pts: Vec<P2> = x.iter().map(|x| place(*x)).collect();
        let near = 2e-9 * total.max(1.0);
        let closed = len2(sub2(pts[0], pts[N])) < 1e-7 * total.max(1.0);
        let shape = |pts: &[P2]| Shape::through(pts, near);
        if closed && let Some(c) = shape(&pts[..N]) {
            return c.curve(&pts, true, self.flat).into_iter().collect();
        }
        let corner = |a: P2, b: P2, c: P2| { let (u, v) = (sub2(b, a), sub2(c, b)); cross2(u, v).atan2(u[0] * v[0] + u[1] * v[1]).abs() > 0.35 };
        if closed {
            // From a corner, or where a straight or round stretch begins.
            let ring = |i: usize| pts[i % N];
            let is = |i: usize| shape(&(i..=i + LEAST).map(ring).collect::<Vec<_>>()).is_some();
            let first = (0..N).find(|i| corner(ring(i + N - 1), ring(*i), ring(i + 1))).or_else(|| (0..N).find(|i| is(*i) && !is(i + N - 1)));
            let Some(first) = first else {
                let p: Vec<Vec3> = pts[..N].iter().step_by(4).map(|p| self.flat.point(*p)).collect();
                return crate::interpolate(&p, 3, true).and_then(|g| Nc::from_geo(&g)).into_iter().collect();
            };
            x = (first..=first + N).map(|i| total * i as f64 / N as f64).collect();
            pts = (first..=first + N).map(ring).collect();
        }
        let around = |x: f64| place(if closed { x.rem_euclid(total) } else { x });
        let mut out = Vec::new();
        let mut rest = vec![pts[0]];
        let mut i = 0;
        let fit = |rest: &mut Vec<P2>, out: &mut Vec<Nc>| {
            let p = std::mem::take(rest);
            let mut from = 0;
            for k in 1..p.len() {
                if k + 1 == p.len() || (k > from && corner(p[k - 1], p[k], p[k + 1])) {
                    let v: Vec<Vec3> = p[from..=k].iter().map(|p| self.flat.point(*p)).collect();
                    // Every other point is enough where there are many.
                    let v = if v.len() > 40 && v.len() % 2 == 1 { v.into_iter().step_by(2).collect() } else { v };
                    out.extend(match v.len() {
                        2 | 3 => Nc::from_geo(&Geo::Polyline { points: v, closed: false }),
                        _ => through(&v),
                    });
                    from = k;
                }
            }
        };
        while i < N {
            let mut end = i + LEAST;
            if end > N || shape(&pts[i..=end]).is_none() {
                i += 1;
                rest.push(pts[i]);
                continue;
            }
            while end < N && shape(&pts[i..=end + 1]).is_some() {
                end += 1;
            }
            let mut run = std::mem::take(&mut rest);
            fit(&mut run, &mut out);
            let kind = shape(&pts[i..=end]).unwrap();
            let mut p = pts[i..=end].to_vec();
            if end < N {
                // It may go on a little past the last point.
                let (mut lo, mut hi) = (x[end], x[end + 1]);
                for _ in 0..12 {
                    let mid = (lo + hi) / 2.0;
                    if kind.off(around(mid)) <= near { lo = mid } else { hi = mid }
                }
                if lo > x[end] {
                    p.push(around(lo));
                }
            }
            out.extend(kind.curve(&p, false, self.flat));
            rest = vec![*p.last().unwrap()];
            i = end;
        }
        fit(&mut rest, &mut out);
        out
    }

    /// The fold crossed when going from `q` square to the line `a`–`b`.
    fn onto_fold(&self, q: Uv, a: Uv, b: Uv) -> Uv {
        let l = dist_uv(a, b);
        if l < 1e-9 {
            return q;
        }
        let d = (-(b.1 - a.1) / l, (b.0 - a.0) / l);
        let at = |k: f64| ((q.0 + d.0 * k).clamp(0.0, 1.0), (q.1 + d.1 * k).clamp(0.0, 1.0));
        let side = |k: f64| { let p = at(k); self.side(p.0, p.1) };
        let mut r = 0.05 * l;
        while r <= l {
            let (mut lo, mut hi) = (side(-r), side(r));
            if lo * hi < 0.0 {
                // False position, halving the side that stays.
                let (mut x, mut y) = (-r, r);
                for _ in 0..20 {
                    let mid = (x * hi - y * lo) / (hi - lo);
                    let v = side(mid);
                    if v == 0.0 || y - x < 1e-12 {
                        return at(mid);
                    }
                    if v * lo > 0.0 {
                        (x, lo, hi) = (mid, v, hi / 2.0);
                    } else {
                        (y, hi, lo) = (mid, v, lo / 2.0);
                    }
                }
                return at((x * hi - y * lo) / (hi - lo));
            }
            r *= 2.0;
        }
        q
    }
}

fn dist_uv(a: Uv, b: Uv) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn inside(poly: &[P2], p: P2) -> bool {
    let mut c = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) {
            c = !c;
        }
    }
    c
}

/// The cubic through evenly spaced points, leaving and arriving the way the points do.
fn through(p: &[Vec3]) -> Option<Nc> {
    use crate::interp::{Closing, Knots, interpolate};
    let n = p.len();
    let way = |at: &dyn Fn(usize) -> Vec3| {
        let k: &[f64] = if n >= 5 { &[-25.0, 48.0, -36.0, 16.0, -3.0] } else { &[-11.0, 18.0, -9.0, 2.0] };
        k.iter().enumerate().fold([0.0; 3], |a, (i, k)| add(a, scale(at(i), *k)))
    };
    let (start, end) = (way(&|i| p[i]), scale(way(&|i| p[n - 1 - i]), -1.0));
    Nc::from_geo(&interpolate(p, 3, Knots::Chord, Some(unit(start)), Some(unit(end)), Closing::Open)?)
}

/// What a stretch of a fold is when it is simple.
enum Shape {
    Line(P2, P2),
    Round(P2, f64),
}

impl Shape {
    /// The line or circle that all the points lie on.
    fn through(p: &[P2], tol: f64) -> Option<Shape> {
        let n = p.len();
        let line = Shape::Line(p[0], p[n - 1]);
        if len2(sub2(p[n - 1], p[0])) > tol && p.iter().all(|q| line.off(*q) <= tol) {
            return Some(line);
        }
        let [a, b, c] = [0, n / 3, 2 * n / 3].map(|i| p[i]);
        let (u, v) = (sub2(b, a), sub2(c, a));
        let d = 2.0 * cross2(u, v);
        let (uu, vv) = (u[0] * u[0] + u[1] * u[1], v[0] * v[0] + v[1] * v[1]);
        if d.abs() < 1e-9 * (uu + vv) {
            return None;
        }
        let mid = [a[0] + (v[1] * uu - u[1] * vv) / d, a[1] + (u[0] * vv - v[0] * uu) / d];
        let round = Shape::Round(mid, len2(sub2(a, mid)));
        p.iter().all(|q| round.off(*q) <= tol).then_some(round)
    }

    fn off(&self, q: P2) -> f64 {
        match self {
            Shape::Line(a, b) => seg_dist(q, *a, *b),
            Shape::Round(mid, r) => (len2(sub2(q, *mid)) - r).abs(),
        }
    }

    /// The exact curve along the points; `closed`: once round.
    fn curve(&self, p: &[P2], closed: bool, flat: &Flat) -> Option<Nc> {
        let (first, last) = (p[0], p[p.len() - 1]);
        let Shape::Round(mid, r) = self else {
            return Nc::from_geo(&Geo::Line { start: flat.point(first), end: flat.point(last) });
        };
        let ccw = cross2(sub2(p[1], *mid), sub2(p[2], *mid)) > 0.0;
        let y = if ccw { flat.y } else { scale(flat.y, -1.0) };
        let angle = |q: P2| { let q = sub2(q, *mid); (if ccw { q[1] } else { -q[1] }).atan2(q[0]) };
        let start = angle(first);
        let (x, y) = (add(scale(flat.x, start.cos()), scale(y, start.sin())), add(scale(flat.x, -start.sin()), scale(y, start.cos())));
        let sweep = if closed { std::f64::consts::TAU } else { (angle(last) - start).rem_euclid(std::f64::consts::TAU) };
        Some(crate::exact::arc(flat.point(*mid), x, y, *r, sweep))
    }
}

fn pressed_pole(q: &[f64; 4], f: &dyn Fn(Vec3) -> Vec3) -> [f64; 4] {
    let p = f(crate::exact::euclid(*q));
    [p[0] * q[3], p[1] * q[3], p[2] * q[3], q[3]]
}

/// A piece of curve `edge` from `a` to `b` (`b < a`: backwards), the covered side on its left.
#[derive(Clone, Copy, Debug)]
struct Piece {
    edge: usize,
    a: f64,
    b: f64,
}

/// `g` pressed onto a plane by `f` (which moves points straight onto it): its outline as flat
/// trimmed faces, outer loops counter-clockwise. `None` when no face folds or lies over another
/// (then the pressed faces are right as they are), when nothing is left of it but lines, or
/// when its outline cannot be followed.
pub fn flattened(g: &Geo, f: &dyn Fn(Vec3) -> Vec3) -> Option<Vec<Geo>> {
    let one = std::slice::from_ref(g);
    let faces = match g {
        Geo::Brep { faces, .. } => faces.as_slice(),
        Geo::Trimmed { .. } | Geo::Surface { .. } => one,
        _ => return None,
    };
    let mut all: Vec<Vec3> = Vec::new();
    for face in faces {
        let Geo::Surface { points, .. } = (match face { Geo::Trimmed { surface, .. } => surface, _ => face }) else { return None };
        all.extend(points.iter().map(|p| f(*p)));
    }
    let flat = Flat::of(&all)?;
    let mut size = 0.0f64;
    // The faces that have an area left, and all their edges.
    let mut pressed = Vec::new();
    let mut curves: Vec<Nc> = Vec::new();
    for face in faces {
        let loops: Vec<Vec<Nc>> = match face {
            Geo::Trimmed { loops, .. } if !loops.is_empty() => loops.iter().map(|l| l.iter().map(Nc::from_geo).collect::<Option<Vec<_>>>()).collect::<Option<_>>()?,
            _ => {
                let s = Srf::of(match face { Geo::Trimmed { surface, .. } => surface, _ => face })?;
                vec![[(1, 0.0), (0, 1.0), (1, 1.0), (0, 0.0)].iter().filter_map(|(d, at)| Nc::from_geo(&s.isocurve(*d, *at))).collect()]
            }
        };
        let p = Pressed::of(face, &loops, f, &flat)?;
        let long = len2(sub2(p.bbox[1], p.bbox[0]));
        let [n, m] = p.grid;
        let area: f64 = (0..n).flat_map(|i| (0..m).map(move |j| (i, j))).map(|(i, j)| {
            let at = |i: usize, j: usize| p.points[i * (m + 1) + j];
            cross2(sub2(at(i + 1, j + 1), at(i, j)), sub2(at(i, j + 1), at(i + 1, j))).abs() / 2.0
        }).sum();
        if area <= 1e-7 * long * long {
            continue;
        }
        size = size.max(long);
        curves.extend(loops.into_iter().flatten().map(|c| Nc { points: c.points.iter().map(|q| pressed_pole(q, f)).collect(), ..c }));
        pressed.push(p);
    }
    let mut folded = false;
    for p in &pressed {
        for run in p.folds() {
            let found = p.fold_curves(&run);
            folded |= !found.is_empty();
            curves.extend(found);
        }
    }
    let off = (3e-4 * size).max(1e-3);
    if !folded && !overlapping(&pressed, off) {
        return None;
    }
    let touch = 1e-3f64.min(1e-4 * size);
    let mut edges: Vec<Edge> = Vec::new();
    for c in curves {
        let e = Edge::of(c, &flat);
        let l = e.len();
        // Poles, and edges that lie on one already there from end to end.
        let same = |o: &Edge| {
            let step = (e.p.len() / 16).max(1);
            (o.len() - l).abs() < 4.0 * touch && e.p.iter().step_by(step).chain(e.p.last()).all(|q| o.nearest(*q, &flat).1 < touch / 4.0)
        };
        if l > touch && !edges.iter().any(same) {
            edges.push(e);
        }
    }
    let cuts = cuts(&edges, &flat, touch);
    let covered = |q: P2| pressed.iter().any(|p| p.covers(q, off));
    let boxes = boxes(&edges);
    let room = |i: usize, q: P2| {
        let far = |j: usize| { let [lo, hi] = boxes[j]; (0..2).map(|d| (lo[d] - q[d]).max(q[d] - hi[d]).max(0.0)).fold(0.0, f64::max) };
        let mut best = 4.0 * off;
        for (j, o) in edges.iter().enumerate() {
            if j != i && far(j) < best {
                // One that runs along this very curve is not beside it.
                let far = o.p.windows(2).map(|w| seg_dist(q, w[0], w[1])).fold(best, f64::min);
                best = if far > 0.02 * touch { far } else { best };
            }
        }
        best
    };
    let mut pieces: Vec<Piece> = Vec::new();
    for (i, e) in edges.iter().enumerate() {
        for w in cuts[i].windows(2) {
            pieces.extend(border(i, e, [w[0], w[1]], off, &flat, &|q| room(i, q), &covered));
        }
    }
    // Edges over each other leave the same piece twice.
    let ends = |p: &Piece| [p.a, (p.a + p.b) / 2.0, p.b].map(|t| edges[p.edge].at(t, &flat));
    let mut kept: Vec<(Piece, [P2; 3])> = Vec::new();
    for p in pieces {
        let e = ends(&p);
        let near = |a: P2, b: P2| len2(sub2(a, b)) < 2.0 * touch;
        if !kept.iter().any(|(k, o)| near(e[0], o[0]) && near(e[2], o[2]) && edges[k.edge].nearest(e[1], &flat).1 < 2.0 * touch) {
            kept.push((p, e));
        }
    }
    let rings = rings(&kept, &edges, &flat, 4.0 * touch)?;
    faces_of(&rings, &edges, &flat, off)
}

/// Whether one face lies over another.
fn overlapping(faces: &[Pressed], off: f64) -> bool {
    faces.iter().enumerate().any(|(i, p)| {
        let [n, m] = p.grid;
        let step = |n: usize| (n / 8).max(1);
        (0..n).step_by(step(n)).any(|a| {
            (0..m).step_by(step(m)).any(|b| {
                let (s, t) = ((a as f64 + 0.5) / n as f64, (b as f64 + 0.5) / m as f64);
                let q = p.at(s, t);
                let there = if p.polygon.is_some() { p.covers(q, off) } else { p.kept(s, t) };
                // Not right at an edge, where the neighbour begins.
                let deep = |o: &Pressed| [[off, 0.0], [-off, 0.0], [0.0, off], [0.0, -off]].iter().all(|d| o.covers([q[0] + d[0], q[1] + d[1]], off));
                there && faces.iter().enumerate().any(|(j, o)| j != i && deep(o))
            })
        })
    })
}

fn boxes(edges: &[Edge]) -> Vec<[P2; 2]> {
    edges.iter().map(|e| {
        e.p.iter().fold([[f64::MAX; 2], [f64::MIN; 2]], |b, p| [[b[0][0].min(p[0]), b[0][1].min(p[1])], [b[1][0].max(p[0]), b[1][1].max(p[1])]])
    }).collect()
}

fn seg_dist(q: P2, a: P2, b: P2) -> f64 {
    let (d, e) = (sub2(b, a), sub2(q, a));
    let l = d[0] * d[0] + d[1] * d[1];
    let k = if l > 0.0 { ((e[0] * d[0] + e[1] * d[1]) / l).clamp(0.0, 1.0) } else { 0.0 };
    len2(sub2(q, lerp2(a, b, k)))
}

/// Where each curve is cut: where another crosses it, or ends on it.
fn cuts(edges: &[Edge], flat: &Flat, touch: f64) -> Vec<Vec<f64>> {
    let mut cuts: Vec<Vec<f64>> = vec![vec![0.0, 1.0]; edges.len()];
    let mut segs: Vec<(f64, f64, usize, usize)> = Vec::new();
    for (i, e) in edges.iter().enumerate() {
        segs.extend(e.p.windows(2).enumerate().map(|(k, w)| (w[0][0].min(w[1][0]), w[0][0].max(w[1][0]), i, k)));
    }
    segs.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (n, &(_, hi, i, k)) in segs.iter().enumerate() {
        let (a, b) = (edges[i].p[k], edges[i].p[k + 1]);
        for &(lo, _, j, l) in &segs[n + 1..] {
            if lo > hi {
                break;
            }
            let (c, d) = (edges[j].p[l], edges[j].p[l + 1]);
            if a[1].max(b[1]) < c[1].min(d[1]) || c[1].max(d[1]) < a[1].min(b[1]) {
                continue;
            }
            if i == j && (k.abs_diff(l) <= 1 || (edges[i].closed() && k.abs_diff(l) + 2 >= edges[i].p.len())) {
                continue;
            }
            let (r, s) = (sub2(b, a), sub2(d, c));
            let den = cross2(r, s);
            if den.abs() < 1e-9 * len2(r) * len2(s) {
                continue;
            }
            let (x, y) = (cross2(sub2(c, a), s) / den, cross2(sub2(c, a), r) / den);
            if !(-1e-9..=1.0 + 1e-9).contains(&x) || !(-1e-9..=1.0 + 1e-9).contains(&y) {
                continue;
            }
            let par = |e: &Edge, k: usize, x: f64| e.t[k] + (e.t[k + 1] - e.t[k]) * x;
            let (mut u, mut v) = (par(&edges[i], k, x), par(&edges[j], l, y));
            for _ in 0..8 {
                let e = sub2(edges[j].at(v, flat), edges[i].at(u, flat));
                let (r, s) = (edges[i].along(u, flat), edges[j].along(v, flat));
                let den = cross2(r, s);
                if len2(e) < 1e-12 || den.abs() < 1e-9 * len2(r) * len2(s) {
                    break;
                }
                let (nu, nv) = ((u + cross2(e, s) / den).clamp(0.0, 1.0), (v + cross2(e, r) / den).clamp(0.0, 1.0));
                if len2(sub2(edges[j].at(nv, flat), edges[i].at(nu, flat))) >= len2(e) {
                    break;
                }
                (u, v) = (nu, nv);
            }
            cuts[i].push(u);
            cuts[j].push(v);
        }
    }
    let boxes = boxes(edges);
    for (i, e) in edges.iter().enumerate() {
        for q in [e.p[0], *e.p.last().unwrap()] {
            for (j, o) in edges.iter().enumerate() {
                let [lo, hi] = boxes[j];
                if i != j && (0..2).all(|d| q[d] > lo[d] - touch && q[d] < hi[d] + touch) {
                    let (t, far) = o.nearest(q, flat);
                    if far < touch {
                        cuts[j].push(t);
                    }
                }
            }
        }
    }
    for (e, c) in edges.iter().zip(&mut cuts) {
        c.sort_by(f64::total_cmp);
        let mut one: Vec<f64> = vec![0.0];
        for &t in c.iter() {
            if e.span(*one.last().unwrap(), t, flat) > touch {
                one.push(t);
            }
        }
        // The end of the curve, not a cut just before it.
        if one.len() > 1 && e.span(*one.last().unwrap(), 1.0, flat) <= touch {
            one.pop();
        }
        one.push(1.0);
        *c = one;
    }
    cuts
}

impl Edge {
    /// About how long the curve is from `a` to `b`.
    fn span(&self, a: f64, b: f64, flat: &Flat) -> f64 {
        let p: Vec<P2> = (0..=4).map(|i| self.at(a + (b - a) * i as f64 / 4.0, flat)).collect();
        p.windows(2).map(|w| len2(sub2(w[1], w[0]))).sum()
    }
}

/// The parts of a curve from `a` to `b` that the body covers on one side only. `room`: how far
/// the nearest other curve is from a point of this one.
fn border(edge: usize, e: &Edge, [a, b]: [f64; 2], off: f64, flat: &Flat, room: &dyn Fn(P2) -> f64, covered: &dyn Fn(P2) -> bool) -> Vec<Piece> {
    const N: usize = 16;
    let par = |k: f64| a + (b - a) * k;
    let off = off.min(0.05 * e.span(a, b, flat));
    // 1: covered on the left, -1: on the right, 0: on both or neither.
    let state = |k: f64, off: f64| -> i8 {
        let (p, d) = (e.at(par(k), flat), e.along(par(k), flat));
        let l = len2(d).max(1e-300);
        let n = [-d[1] / l * off, d[0] / l * off];
        covered([p[0] + n[0], p[1] + n[1]]) as i8 - covered([p[0] - n[0], p[1] - n[1]]) as i8
    };
    // Only where no other curve is as near as the look aside: next to one, that curve's far side
    // would be seen.
    let at: Vec<(f64, f64)> = (0..N).map(|i| (i as f64 + 0.5) / N as f64).map(|k| (k, room(e.at(par(k), flat)))).collect();
    let clear: Vec<f64> = at.iter().filter(|p| p.1 > 2.0 * off).map(|p| p.0).collect();
    // A few of them tell.
    let clear: Vec<f64> = if clear.len() > 6 { (0..6).map(|i| clear[i * (clear.len() - 1) / 5]).collect() } else { clear };
    let piece = |x: f64, y: f64, s: i8| (s != 0).then(|| if s > 0 { Piece { edge, a: par(x), b: par(y) } } else { Piece { edge, a: par(y), b: par(x) } });
    if clear.is_empty() {
        let best = at.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        return piece(0.0, 1.0, state(best.0, (0.4 * best.1).min(off))).into_iter().collect();
    }
    let s: Vec<i8> = clear.iter().map(|k| state(*k, off)).collect();
    let mut out = Vec::new();
    let mut from = 0.0;
    for i in 1..=clear.len() {
        if i < clear.len() && s[i] == s[i - 1] {
            continue;
        }
        let to = if i == clear.len() {
            1.0
        } else {
            // It changes without a curve to cut it: right where it does.
            let (mut lo, mut hi) = (clear[i - 1], clear[i]);
            for _ in 0..30 {
                let mid = (lo + hi) / 2.0;
                if state(mid, off) == s[i - 1] { lo = mid } else { hi = mid }
            }
            (lo + hi) / 2.0
        };
        out.extend(piece(from, to, s[i - 1]));
        from = to;
    }
    out
}

/// The pieces end to end as closed rings, the covered side on their left.
fn rings(pieces: &[(Piece, [P2; 3])], edges: &[Edge], flat: &Flat, tol: f64) -> Option<Vec<Vec<Piece>>> {
    let way = |p: &Piece, start: bool| {
        let (t, h) = if start { (p.a, 0.02) } else { (p.b, -0.02) };
        let q = edges[p.edge].at(t + (p.b - p.a) * h, flat);
        let o = edges[p.edge].at(t, flat);
        let d = sub2(q, o);
        d[1].atan2(d[0])
    };
    let mut used = vec![false; pieces.len()];
    let mut out = Vec::new();
    while let Some(first) = used.iter().position(|u| !u) {
        let mut ring = vec![pieces[first].0];
        used[first] = true;
        let start = pieces[first].1[0];
        let mut end = pieces[first].1[2];
        loop {
            let back = way(ring.last().unwrap(), false);
            // The first piece met when turning clockwise from the way back; closing the ring is
            // one of the choices.
            let turn = |a: f64| { let t = (back - a).rem_euclid(std::f64::consts::TAU); if t < 1e-6 { std::f64::consts::TAU } else { t } };
            let mut best: Option<(f64, Option<usize>)> = None;
            if len2(sub2(end, start)) < tol {
                best = Some((turn(way(&ring[0], true)), None));
            }
            for (i, (p, e)) in pieces.iter().enumerate() {
                if !used[i] && len2(sub2(e[0], end)) < tol {
                    let t = turn(way(p, true));
                    if best.is_none_or(|b| t < b.0) {
                        best = Some((t, Some(i)));
                    }
                }
            }
            match best? {
                (_, None) => break,
                (_, Some(i)) => {
                    used[i] = true;
                    ring.push(pieces[i].0);
                    end = pieces[i].1[2];
                }
            }
        }
        out.push(merged(ring, edges));
    }
    Some(out)
}

/// Pieces that go on along one curve as one.
fn merged(ring: Vec<Piece>, edges: &[Edge]) -> Vec<Piece> {
    let goes_on = |p: &Piece, q: &Piece| {
        let seam = edges[p.edge].closed() && ((p.b == 1.0 && q.a == 0.0) || (p.b == 0.0 && q.a == 1.0));
        p.edge == q.edge && (p.b > p.a) == (q.b > q.a) && (p.b == q.a || seam)
    };
    let mut runs: Vec<Vec<Piece>> = Vec::new();
    for p in ring {
        match runs.last_mut() {
            Some(r) if goes_on(r.last().unwrap(), &p) => r.push(p),
            _ => runs.push(vec![p]),
        }
    }
    if runs.len() > 1 && goes_on(runs.last().unwrap().last().unwrap(), &runs[0][0]) {
        let last = runs.pop().unwrap();
        runs[0].splice(0..0, last);
    }
    // Over the seam of a closed curve it stays two pieces, unless it is the whole curve.
    runs.into_iter().flat_map(|r| {
        let mut out: Vec<Piece> = Vec::new();
        for p in &r {
            match out.last_mut() {
                Some(o) if o.b == p.a => o.b = p.b,
                _ => out.push(*p),
            }
        }
        if out.len() == 2 && out[0].a == out[1].b {
            let up = out[0].b > out[0].a;
            return vec![Piece { edge: out[0].edge, a: if up { 0.0 } else { 1.0 }, b: if up { 1.0 } else { 0.0 } }];
        }
        out
    }).collect()
}

/// Flat faces bounded by the rings, holes in the face round them.
fn faces_of(rings: &[Vec<Piece>], edges: &[Edge], flat: &Flat, off: f64) -> Option<Vec<Geo>> {
    let mut loops: Vec<(Vec<Nc>, Vec<P2>, f64)> = Vec::new();
    for ring in rings {
        let mut curves = Vec::new();
        for p in ring {
            let (a, b) = (p.a.min(p.b), p.a.max(p.b));
            let c = &edges[p.edge].c;
            let c = if a <= 0.0 && b >= 1.0 { c.clone() } else { c.part(a, b)? };
            curves.push(if p.b > p.a { c } else { c.reversed() });
        }
        // Exactly end to end.
        let n = curves.len();
        for i in 0..n {
            let j = (i + 1) % n;
            let mid = scale(add(curves[i].end(), curves[j].start()), 0.5);
            let put = |h: &mut [f64; 4]| *h = [mid[0] * h[3], mid[1] * h[3], mid[2] * h[3], h[3]];
            put(curves[i].points.last_mut()?);
            put(&mut curves[j].points[0]);
        }
        let line: Vec<P2> = crate::ribbon::samples(&curves, 128).iter().map(|p| flat.at(*p)).collect();
        let area = line.windows(2).map(|w| cross2(w[0], w[1])).sum::<f64>() / 2.0;
        // A sliver between two edges that are one within the tolerance is no hole.
        if area.abs() > off * off {
            loops.push((curves, line, area));
        }
    }
    let mut out: Vec<(usize, Vec<Vec<Nc>>)> = loops.iter().enumerate().filter(|(_, l)| l.2 > 0.0).map(|(i, l)| (i, vec![l.0.clone()])).collect();
    for hole in loops.iter().filter(|l| l.2 < 0.0) {
        let q = hole.1[hole.1.len() / 3];
        let home = out.iter_mut().filter(|(i, _)| inside(&loops[*i].1, q)).min_by(|a, b| loops[a.0].2.total_cmp(&loops[b.0].2))?;
        home.1.push(hole.0.clone());
    }
    let face = |(i, rings): (usize, Vec<Vec<Nc>>)| {
        let line = &loops[i].1;
        let (lo, hi) = line.iter().fold(([f64::MAX; 2], [f64::MIN; 2]), |(a, b), p| ([a[0].min(p[0]), a[1].min(p[1])], [b[0].max(p[0]), b[1].max(p[1])]));
        let m = 0.05 * (hi[0] - lo[0]).max(hi[1] - lo[1]);
        let corner = |x: f64, y: f64| flat.point([x, y]);
        let plane = Geo::Surface {
            degree: [1, 1],
            size: [2, 2],
            points: vec![corner(lo[0] - m, lo[1] - m), corner(lo[0] - m, hi[1] + m), corner(hi[0] + m, lo[1] - m), corner(hi[0] + m, hi[1] + m)],
            weights: Vec::new(),
            knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
        };
        Geo::Trimmed { surface: Box::new(plane), loops: rings.iter().map(|r| r.iter().map(Nc::to_geo).collect()).collect(), display: None }
    };
    (!out.is_empty()).then(|| out.into_iter().map(face).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{PI, TAU};

    fn down(p: Vec3) -> Vec3 {
        [p[0], p[1], 0.0]
    }

    /// The surface of an arc (in the plane through the axis, `r` round `[ring, z]`, from angle
    /// `a` to `b`) turned once round z, tilted by `tilt` about y.
    fn turned(ring: f64, r: f64, a: f64, b: f64, tilt: f64) -> Geo {
        let arc = crate::exact::arc([ring, 0.0, 0.0], [a.cos(), 0.0, a.sin()], [-a.sin(), 0.0, a.cos()], r, b - a);
        let round = crate::exact::arc([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 1.0, TAU);
        let rows: Vec<Vec<crate::exact::H>> = round.points.iter().map(|c| {
            arc.points.iter().map(|p| {
                let (x, z, w) = (p[0], p[2], p[3]);
                let q = [x * c[0], x * c[1], z * c[3], w * c[3]];
                [q[0] * tilt.cos() + q[2] * tilt.sin(), q[1], q[2] * tilt.cos() - q[0] * tilt.sin(), q[3]]
            }).collect()
        }).collect();
        crate::exact::surface(&rows, [round.degree, arc.degree], [round.knots.clone(), arc.knots.clone()])
    }

    /// Area of the flat faces, and the number of loops and of curves.
    fn measure(faces: &[Geo]) -> (f64, usize, usize) {
        let mut out = (0.0, 0, 0);
        for f in faces {
            let Geo::Trimmed { loops, .. } = f else { panic!() };
            for l in loops {
                let c: Vec<Nc> = l.iter().map(|c| Nc::from_geo(c).unwrap()).collect();
                let p = crate::ribbon::samples(&c, 4000);
                assert!(dist(p[0], *p.last().unwrap()) < 1e-9);
                assert!(p.iter().all(|p| p[2].abs() < 1e-9));
                out.0 += p.windows(2).map(|w| w[0][0] * w[1][1] - w[0][1] * w[1][0]).sum::<f64>() / 2.0;
                out.1 += 1;
                out.2 += c.len();
            }
        }
        out
    }

    #[test]
    fn a_sphere_becomes_a_disc_and_a_torus_a_ring() {
        for tilt in [0.0, 0.4, PI / 2.0] {
            let ball = turned(0.0, 5.0, -PI / 2.0, PI / 2.0, tilt);
            let (area, loops, curves) = measure(&flattened(&ball, &down).unwrap());
            assert!((area - PI * 25.0).abs() < 1e-3, "{tilt}: {area}");
            assert_eq!(loops, 1, "{tilt}");
            assert!(curves <= 2, "{tilt}: {curves}");
        }
        for seam in [0.0, 1.0, PI] {
            let ring = turned(10.0, 2.0, seam, seam + TAU, 0.0);
            let (area, loops, curves) = measure(&flattened(&ring, &down).unwrap());
            assert!((area - PI * (144.0 - 64.0)).abs() < 1e-3, "{seam}: {area}");
            assert_eq!((loops, curves), (2, 2), "{seam}");
        }
    }

    #[test]
    fn a_tilted_torus_and_a_standing_one_keep_their_outline() {
        // The outline is the ellipse of the centre circle set out by the tube's radius.
        let (big, r, tilt) = (10.0, 2.0, 0.5f64);
        let (area, loops, _) = measure(&flattened(&turned(big, r, 0.3, 0.3 + TAU, tilt), &down).unwrap());
        let (a, b) = (big, big * tilt.cos());
        let n = 200_000;
        let length: f64 = (0..n).map(|i| { let t = TAU * (i as f64 + 0.5) / n as f64; (a * t.sin()).hypot(b * t.cos()) * TAU / n as f64 }).sum();
        assert_eq!(loops, 2);
        assert!((area - 2.0 * r * length).abs() < 5e-3, "{area} {}", 2.0 * r * length);
        // On its edge: a slot 2 · 2 wide.
        let (area, loops, _) = measure(&flattened(&turned(big, r, 0.3, 0.3 + TAU, PI / 2.0), &down).unwrap());
        assert_eq!(loops, 1);
        assert!((area - (40.0 * 2.0 + PI * 4.0)).abs() < 1e-3, "{area}");
    }

    #[test]
    fn a_cut_ball_keeps_what_its_trims_leave() {
        // The ball above z = 3 (a cap of radius 4): no fold, stays as it is; below z = 3: the
        // whole disc.
        let ball = turned(0.0, 5.0, -PI / 2.0, PI / 2.0, 0.0);
        let rim = Geo::Circle { center: [0.0, 0.0, 3.0], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], radius: 4.0 };
        let back = Nc::from_geo(&rim).unwrap().reversed().to_geo();
        let face = |c: &Geo| Geo::Trimmed { surface: Box::new(ball.clone()), loops: vec![vec![c.clone()]], display: None };
        assert!(flattened(&face(&rim), &down).is_none());
        let (area, loops, _) = measure(&flattened(&face(&back), &down).unwrap());
        assert!((area - PI * 25.0).abs() < 1e-3 && loops == 1, "{area} {loops}");
        // Half a ball cut upright (x > 3), seen from above: a segment of the disc.
        let rim = Geo::Circle { center: [3.0, 0.0, 0.0], x: [0.0, 1.0, 0.0], y: [0.0, 0.0, 1.0], radius: 4.0 };
        let back = Nc::from_geo(&rim).unwrap().reversed().to_geo();
        let part = 25.0 * 0.6f64.acos() - 12.0;
        for (c, want) in [(&rim, part), (&back, PI * 25.0 - part)] {
            let (area, loops, _) = measure(&flattened(&face(c), &down).unwrap());
            // The loop's own direction does not say which part is kept when it closes on the
            // surface: the first loop is the outer one.
            assert!(((area - want).abs() < 2e-3 || (area - part).abs() < 2e-3) && loops == 1, "{area} {want} {loops}");
        }
    }

    #[test]
    fn a_face_that_does_not_fold_is_left_alone() {
        let hill = crate::exact::surface(&[vec![[0.0, 0.0, 0.0, 1.0], [0.0, 5.0, 2.0, 1.0]], vec![[4.0, 0.0, 3.0, 1.0], [4.0, 5.0, 3.0, 1.0]]], [1, 1], [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]]);
        assert!(flattened(&hill, &down).is_none());
        // Standing upright nothing is left.
        let wall = crate::exact::surface(&[vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 2.0, 1.0]], vec![[4.0, 0.0, 0.0, 1.0], [4.0, 0.0, 3.0, 1.0]]], [1, 1], [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]]);
        assert!(flattened(&wall, &down).is_none());
    }
}
