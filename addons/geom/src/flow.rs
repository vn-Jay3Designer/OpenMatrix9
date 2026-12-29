// SPDX-License-Identifier: LGPL-2.1-or-later
//! Moving points from one curve or surface to another (Flow Along Curve, Flow Along Surface,
//! Smart Flow, the arrays along curves): what lies `x` along and `y`, `z` beside the base comes
//! to lie `x` along and `y`, `z` beside the target.
use crate::mesh::Frame;
use crate::nurbs::Srf;
use om9_addon_abi::session::{Geo, Selected, SelectedMesh, Vec3, add, cross, dist, dot, norm, scale, sub, unit};

/// A curve measured by its length, with a frame at every place: x along it, z "up" from it.
#[derive(Debug, Clone)]
pub struct Rail {
    pts: Vec<Vec3>,
    tan: Vec<Vec3>,
    up: Vec<Vec3>,
    len: Vec<f64>,
    pub closed: bool,
}

impl Rail {
    /// The curve from its start (or its end when `backwards`), `None` for no length. `up` is the
    /// direction that should point away from the curve: a flat curve lying across it (a ring
    /// circle seen from the front) keeps its "up" outward in its own plane, any other curve
    /// as near `up` as it can.
    pub fn new(at: &dyn Fn(f64) -> Option<Vec3>, closed: bool, backwards: bool, up: Vec3) -> Option<Rail> {
        const N: usize = 2048;
        let t = |i: usize| { let t = i as f64 / N as f64; if backwards { 1.0 - t } else { t } };
        let mut pts = (0..=N).map(|i| at(t(i))).collect::<Option<Vec<_>>>()?;
        pts.dedup_by(|a, b| dist(*a, *b) < 1e-12);
        if closed && pts.len() > 2 && dist(pts[0], pts[pts.len() - 1]) > 1e-9 {
            pts.push(pts[0]);
        }
        let n = pts.len();
        if n < 2 {
            return None;
        }
        let mut len = vec![0.0];
        for w in pts.windows(2) {
            len.push(len[len.len() - 1] + dist(w[0], w[1]));
        }
        // The tangent of the parabola through each point and its neighbours.
        let tan: Vec<Vec3> = (0..n).map(|i| {
            let (a, b, c, at) = match i {
                _ if n == 2 => return unit(sub(pts[1], pts[0])),
                0 if closed => (pts[n - 2], pts[0], pts[1], 1),
                i if i == n - 1 && closed => (pts[n - 2], pts[0], pts[1], 1),
                0 => (pts[0], pts[1], pts[2], 0),
                i if i == n - 1 => (pts[n - 3], pts[n - 2], pts[n - 1], 2),
                i => (pts[i - 1], pts[i], pts[i + 1], 1),
            };
            let (h0, h1) = (dist(a, b), dist(b, c));
            let (d0, d1) = (scale(sub(b, a), 1.0 / h0), scale(sub(c, b), 1.0 / h1));
            let bend = scale(sub(d1, d0), 1.0 / (h0 + h1));
            let mid = add(d0, scale(bend, h0));
            unit(match at { 0 => sub(mid, scale(bend, 2.0 * h0)), 2 => add(mid, scale(bend, 2.0 * h1)), _ => mid })
        }).collect();
        // The plane the curve lies in, if it is flat but not straight.
        let mut area = [0.0; 3];
        for w in pts.windows(2) {
            area = add(area, cross(sub(w[0], pts[0]), sub(w[1], pts[0])));
        }
        let size = len[n - 1];
        let normal = (norm(area) > 1e-6 * size * size).then(|| unit(area))
            .filter(|m| pts.iter().all(|&p| dot(sub(p, pts[0]), *m).abs() < 1e-6 * size));
        let up = unit(up);
        let level = |t: Vec3, u: Vec3| -> Vec3 {
            let v = sub(u, scale(t, dot(u, t)));
            if norm(v) > 1e-6 { return unit(v); }
            let other = if t[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            unit(sub(other, scale(t, dot(other, t))))
        };
        let ups: Vec<Vec3> = match normal {
            Some(m) if dot(m, up).abs() > 0.7 => vec![scale(m, dot(m, up).signum()); n],
            Some(m) => {
                let side: Vec<Vec3> = tan.iter().map(|&t| cross(t, m)).collect();
                let middle = scale(pts.iter().fold([0.0; 3], |a, &p| add(a, p)), 1.0 / n as f64);
                let out: f64 = if closed {
                    (0..n).map(|i| dot(side[i], sub(pts[i], middle))).sum()
                } else {
                    side.iter().map(|&s| dot(s, up)).sum()
                };
                side.into_iter().map(|s| scale(s, if out < 0.0 { -1.0 } else { 1.0 })).collect()
            }
            None => {
                // Carried along without turning about the curve; round a closed one the turn left
                // over at the end is spread over its length.
                let mut ups = vec![level(tan[0], up)];
                for i in 1..n {
                    ups.push(level(tan[i], ups[i - 1]));
                }
                if closed {
                    let (a, b) = (ups[n - 1], ups[0]);
                    let turn = dot(cross(a, b), tan[0]).atan2(dot(a, b));
                    for i in 0..n {
                        let (s, c) = (turn * len[i] / size).sin_cos();
                        ups[i] = add(scale(ups[i], c), scale(cross(tan[i], ups[i]), s));
                    }
                }
                ups
            }
        };
        (size > 1e-12).then_some(Rail { pts, tan, up: ups, len, closed })
    }

    pub fn of(s: &Selected, backwards: bool, up: Vec3) -> Option<Rail> {
        let ends = |p: Option<Vec3>, q: Option<Vec3>| p.zip(q).is_some_and(|(p, q)| dist(p, q) < 1e-9);
        match &s.exact {
            Some(g) => {
                let at = |t: f64| crate::eval_geo(g, t);
                Rail::new(&at, s.closed || matches!(g, Geo::Circle { .. }) || ends(at(0.0), at(1.0)), backwards, up)
            }
            None => {
                let g = Geo::Polyline { points: s.points.clone(), closed: s.closed };
                (s.points.len() > 1).then(|| Rail::new(&|t| crate::eval_geo(&g, t), s.closed, backwards, up)).flatten()
            }
        }
    }

    pub fn length(&self) -> f64 {
        self.len[self.len.len() - 1]
    }

    /// The frame `s` along the curve; before the start and past the end of an open curve it goes
    /// straight on, round a closed one it goes round again.
    pub fn frame(&self, s: f64) -> Frame {
        let l = self.length();
        let x = if self.closed { s.rem_euclid(l) } else { s.clamp(0.0, l) };
        let i = self.len.partition_point(|&v| v <= x).clamp(1, self.len.len() - 1) - 1;
        let h = self.len[i + 1] - self.len[i];
        let k = if h > 0.0 { (x - self.len[i]) / h } else { 0.0 };
        let (a, b, ta, tb) = (self.pts[i], self.pts[i + 1], self.tan[i], self.tan[i + 1]);
        let (k2, k3) = (k * k, k * k * k);
        let p = add(add(scale(a, 2.0 * k3 - 3.0 * k2 + 1.0), scale(ta, (k3 - 2.0 * k2 + k) * h)),
            add(scale(b, 3.0 * k2 - 2.0 * k3), scale(tb, (k3 - k2) * h)));
        let mix = |p: Vec3, q: Vec3| unit(add(scale(p, 1.0 - k), scale(q, k)));
        let t = mix(ta, tb);
        let origin = if self.closed { p } else { add(p, scale(t, s - x)) };
        Frame::new(origin, mix(self.up[i], self.up[i + 1]), t)
    }

    /// How far along the curve the place nearest to `p` is (beyond the ends of an open curve too).
    pub fn closest(&self, p: Vec3) -> f64 {
        let n = self.pts.len();
        let step = (n / 128).max(1);
        let near = |i: usize| dist(self.pts[i], p);
        let mut best = (0..n).step_by(step).chain([n - 1]).min_by(|&a, &b| near(a).total_cmp(&near(b))).unwrap_or(0);
        for i in best.saturating_sub(step)..=(best + step).min(n - 1) {
            if near(i) < near(best) { best = i; }
        }
        let mut s = self.len[best];
        for _ in 0..12 {
            let f = self.frame(s);
            let d = dot(sub(p, f.origin), f.x);
            // Newton with the bend of the curve, never further than a straight one would go.
            let h = 1e-4 * self.length();
            let bend = scale(sub(self.frame(s + h).x, self.frame(s - h).x), 0.5 / h);
            let slope = (1.0 - dot(sub(p, f.origin), bend)).max(0.2);
            let move_by = (d / slope).clamp(-self.length() / 64.0, self.length() / 64.0);
            // Past an end: straight on.
            let ahead = !self.closed && (s <= 0.0 && d < 0.0 || s >= self.length() && d > 0.0);
            s += if ahead { d } else { move_by };
            if d.abs() < 1e-12 { break; }
        }
        s
    }
}

/// A surface measured from one of its corners, with places beside it and beyond its edges.
pub struct Sheet<'a> {
    srf: Srf<'a>,
    /// A flat parallelogram: its corner and sides.
    flat: Option<(Vec3, Vec3, Vec3)>,
    closed: [bool; 2],
    /// Counted from the far side in each direction.
    flip: [bool; 2],
    /// The normal turned over: a face of a solid whose surface points into it.
    over: bool,
}

impl<'a> Sheet<'a> {
    /// The surface of a selected object: itself, or the face (trims left aside) under `at`.
    pub fn of(g: &'a Geo, at: Option<Vec3>) -> Option<Sheet<'a>> {
        let srf = face(g, at)?;
        let c = |s: f64, t: f64| srf.at_st(s, t);
        let (o, a, b) = (c(0.0, 0.0), sub(c(1.0, 0.0), c(0.0, 0.0)), sub(c(0.0, 1.0), c(0.0, 0.0)));
        let grid = |f: &dyn Fn(f64, f64) -> f64| (0..=8).flat_map(|i| (0..=8).map(move |j| (i as f64 / 8.0, j as f64 / 8.0)))
            .map(|(s, t)| f(s, t)).fold(0.0, f64::max);
        let size = norm(a).max(norm(b));
        let flat = (norm(cross(a, b)) > 1e-9 && grid(&|s, t| dist(c(s, t), add(o, add(scale(a, s), scale(b, t))))) < 1e-9 * size.max(1.0))
            .then_some((o, a, b));
        let same = |dir: usize| flat.is_none() && (0..=8).all(|i| {
            let k = i as f64 / 8.0;
            let (p, q) = if dir == 0 { (c(0.0, k), c(1.0, k)) } else { (c(k, 0.0), c(k, 1.0)) };
            dist(p, q) < 1e-6
        });
        Some(Sheet { closed: [same(0), same(1)], srf, flat, flip: [false; 2], over: false })
    }

    /// Count from the corner nearest to `at`.
    pub fn from_corner(mut self, at: Option<Vec3>) -> Sheet<'a> {
        if let Some(p) = at {
            let (s, t) = self.srf.closest_st(p);
            self.flip = [s > 0.5, t > 0.5];
        }
        self
    }

    /// The normal on the side the object shows: for a face of a solid, out of the solid.
    /// `mesh` is the object's display mesh, whose triangles all face out.
    pub fn facing_out(mut self, mesh: Option<&SelectedMesh>, at: Option<Vec3>) -> Sheet<'a> {
        let Some(m) = mesh else { return self };
        let (p, _, _, n) = match at {
            Some(p) => { let l = self.local(p); self.place(l[0].clamp(0.0, 1.0), l[1].clamp(0.0, 1.0)) }
            None => self.place(0.5, 0.5),
        };
        // Near an edge a triangle of the next face is as close: the one most in line decides.
        let near: Vec<(f64, f64)> = m.triangles.iter().filter_map(|t| {
            let [a, b, c] = t.map(|i| m.vertices[i as usize]);
            let f = cross(sub(b, a), sub(c, a));
            (norm(f) > 1e-18).then(|| (dist(p, crate::sdf::closest_on_triangle(p, a, b, c)), dot(unit(f), n)))
        }).collect::<Vec<_>>();
        let least = near.iter().map(|x| x.0).fold(f64::INFINITY, f64::min);
        let facing = near.iter().filter(|x| x.0 <= least + 1e-6).map(|x| x.1).max_by(|a, b| a.abs().total_cmp(&b.abs()));
        self.over ^= facing.is_some_and(|f| f < 0.0);
        self
    }

    /// A surface that runs round (a ring's outside) faces away from its middle.
    pub fn round_out(mut self) -> Sheet<'a> {
        if self.closed == [false; 2] { return self; }
        let at: Vec<(Vec3, Vec3)> = (0..8).flat_map(|i| (0..8).map(move |j| (i as f64 / 8.0, (j as f64 + 0.5) / 8.0)))
            .map(|(a, b)| if self.closed[0] { (a, b) } else { (b, a) })
            .map(|(s, t)| { let (p, _, _, n) = self.place(s, t); (p, n) }).collect();
        let c = scale(at.iter().fold([0.0; 3], |m, x| add(m, x.0)), 1.0 / at.len() as f64);
        self.over ^= at.iter().map(|(p, n)| dot(sub(*p, c), *n)).sum::<f64>() < 0.0;
        self
    }

    fn own(&self, s: f64, t: f64) -> (f64, f64) {
        (if self.flip[0] { 1.0 - s } else { s }, if self.flip[1] { 1.0 - t } else { t })
    }

    /// The surface's point, its steps per unit of `s` and `t`, and its unit normal; past an edge
    /// the surface goes straight on, or round again where it is closed.
    fn place(&self, s: f64, t: f64) -> (Vec3, Vec3, Vec3, Vec3) {
        let (s, t) = self.own(s, t);
        if let Some((o, a, b)) = self.flat {
            return (add(o, add(scale(a, s), scale(b, t))), a, b, self.side(unit(cross(a, b))));
        }
        let within = |v: f64, closed: bool| if closed { v.rem_euclid(1.0) } else { v.clamp(0.0, 1.0) };
        let (x, y) = (within(s, self.closed[0]), within(t, self.closed[1]));
        const H: f64 = 1e-5;
        let step = |dir: usize| {
            let v = if dir == 0 { x } else { y };
            let (lo, hi) = if self.closed[dir] { (v - H, v + H) } else { ((v - H).max(0.0), (v + H).min(1.0)) };
            let at = |v: f64| { let v = within(v, self.closed[dir]); if dir == 0 { self.srf.at_st(v, y) } else { self.srf.at_st(x, v) } };
            scale(sub(at(hi), at(lo)), 1.0 / (hi - lo))
        };
        let (a, b) = (step(0), step(1));
        let mut n = cross(a, b);
        if norm(n) < 1e-9 {
            n = self.pole(x, y, norm(a) < norm(b));
        }
        let p = self.srf.at_st(x, y);
        let past = |v: f64, x: f64, closed: bool| if closed { 0.0 } else { v - x };
        (add(p, add(scale(a, past(s, x, self.closed[0])), scale(b, past(t, y, self.closed[1])))), a, b, self.side(unit(n)))
    }

    /// The normal where one direction shrinks to a point (the top of a sphere): the mean of the
    /// normals round it.
    fn pole(&self, x: f64, y: f64, round_s: bool) -> Vec3 {
        const E: f64 = 1e-3;
        let sum = (0..32).fold([0.0; 3], |m, i| {
            let k = (i as f64 + 0.5) / 32.0;
            let (s, t) = if round_s { (k, y.clamp(E, 1.0 - E)) } else { (x.clamp(E, 1.0 - E), k) };
            add(m, self.srf.normal_st(s, t))
        });
        unit(sum)
    }

    /// The foot of `x` on the surface near its own `(s, t)`, and the normal there; beside an
    /// edge the surface goes straight on.
    fn foot(&self, x: Vec3, near: (f64, f64)) -> (Vec3, Vec3, (f64, f64)) {
        if let Some((o, a, b)) = self.flat {
            let n = self.side(unit(cross(a, b)));
            return (add(x, scale(n, -dot(sub(x, o), n))), n, near);
        }
        let off = |(s, t): (f64, f64)| {
            let p = self.srf.at_st(s, t);
            let short = |c: &dyn Fn(f64) -> Vec3| dist(c(0.0), c(0.5)) + dist(c(0.0), c(0.25)) < 1e-7;
            let n = if short(&|v| self.srf.at_st(v, t)) { self.pole(s, t, true) }
                else if short(&|v| self.srf.at_st(s, v)) { self.pole(s, t, false) }
                else { self.srf.normal_st(s, t) };
            let r = sub(x, p);
            (p, n, sub(r, scale(n, dot(r, n))))
        };
        let mut st = self.srf.settle(x, near.0, near.1);
        let (mut p, mut n, mut rest) = off(st);
        if norm(rest) > 1e-7 {
            st = self.srf.closest_st(x);
            (p, n, rest) = off(st);
        }
        (add(p, rest), self.side(n), st)
    }

    /// Where `p` is: along the two directions (0 to 1 over the surface) and above it.
    pub fn local(&self, p: Vec3) -> Vec3 {
        let solve = |r: Vec3, a: Vec3, b: Vec3| {
            let (aa, ab, bb) = (dot(a, a), dot(a, b), dot(b, b));
            let (x, y) = (dot(r, a), dot(r, b));
            let det = aa * bb - ab * ab;
            if det > 1e-14 * aa * bb { ((bb * x - ab * y) / det, (aa * y - ab * x) / det) } else { (0.0, 0.0) }
        };
        if let Some((o, a, b)) = self.flat {
            let n = self.side(unit(cross(a, b)));
            let (s, t) = solve(sub(p, o), a, b);
            let (s, t) = self.own(s, t);
            return [s, t, dot(sub(p, o), n)];
        }
        let (s, t) = self.srf.closest_st(p);
        let (s, t) = self.own(s, t);
        let (q, a, b, n) = self.place(s, t);
        let r = sub(p, q);
        let h = dot(r, n);
        let (x, y) = solve(sub(r, scale(n, h)), a, b);
        let on_edge = |v: f64, d: f64| if v < 1e-6 && d < 0.0 || v > 1.0 - 1e-6 && d > 0.0 { d } else { 0.0 };
        let (x, y) = self.own_steps(x, y);
        [s + on_edge(s, x), t + on_edge(t, y), h]
    }

    /// Whether the surface runs back into itself in this direction.
    pub fn closed(&self, dir: usize) -> bool {
        self.closed[dir]
    }

    /// At a place: the point, what one unit of each direction moves it by, and the normal.
    pub fn steps(&self, s: f64, t: f64) -> (Vec3, Vec3, Vec3, Vec3) {
        let (p, a, b, n) = self.place(s, t);
        (p, if self.flip[0] { scale(a, -1.0) } else { a }, if self.flip[1] { scale(b, -1.0) } else { b }, n)
    }

    fn side(&self, n: Vec3) -> Vec3 {
        if self.over { scale(n, -1.0) } else { n }
    }

    fn own_steps(&self, x: f64, y: f64) -> (f64, f64) {
        (if self.flip[0] { -x } else { x }, if self.flip[1] { -y } else { y })
    }

    /// The point with these [`Sheet::local`] numbers.
    pub fn point(&self, l: Vec3) -> Vec3 {
        let (p, _, _, n) = self.place(l[0], l[1]);
        add(p, scale(n, l[2]))
    }

    /// The frame at a place: x along the first direction, z the surface's normal.
    pub fn frame(&self, s: f64, t: f64) -> Frame {
        let (p, a, _, n) = self.steps(s, t);
        Frame::new(p, n, a)
    }

    /// How long the surface is in its two directions: the mean of a few curves along each.
    pub fn sizes(&self) -> [f64; 2] {
        let long = |dir: usize| (0..=4).map(|k| {
            let k = k as f64 / 4.0;
            let at = |i: usize| { let v = i as f64 / 256.0; if dir == 0 { self.srf.at_st(v, k) } else { self.srf.at_st(k, v) } };
            (0..256).map(|i| dist(at(i), at(i + 1))).sum::<f64>()
        }).sum::<f64>() / 5.0;
        [long(0), long(1)]
    }
}

/// The surface of an object, trims left aside: of several faces the one nearest to `at`.
fn face(g: &Geo, at: Option<Vec3>) -> Option<Srf<'_>> {
    match g {
        Geo::Surface { .. } => Srf::of(g),
        Geo::Trimmed { surface, .. } => Srf::of(surface),
        Geo::Brep { faces, .. } => {
            let away = |s: &Srf| at.map_or(0.0, |p| { let (a, b) = s.closest_st(p); dist(s.at_st(a, b), p) });
            faces.iter().filter_map(|f| face(f, None)).map(|s| (away(&s), s)).min_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1)
        }
        _ => None,
    }
}

/// A flat drawing wrapped on a surface round one place: lengths from the place stay true, and
/// what lies above the drawing lies above the surface. Worked out once on a grid over the
/// drawing, so that it is smooth and quick also over the top of a sphere, where the surface's
/// own directions meet.
pub struct Wrap {
    lo: [f64; 2],
    step: [f64; 2],
    n: usize,
    at: Vec<Vec3>,
    up: f64,
}

impl Wrap {
    /// `frame`: at the place on the surface, x and y along the drawing's. `rect`: the drawing's
    /// size in that frame. `n`: the grid.
    pub fn new(sheet: &Sheet, frame: &Frame, rect: [[f64; 2]; 2], n: usize) -> Wrap {
        let long = [0, 1].map(|i| (rect[1][i] - rect[0][i]).max(1e-6));
        let step = long.map(|l| l / n as f64);
        let start = sheet.srf.closest_st(frame.origin);
        let (p0, n0, start) = sheet.foot(frame.origin, start);
        let mut at = Vec::with_capacity((n + 3) * (n + 3));
        for i in 0..n + 3 {
            for j in 0..n + 3 {
                let (x, y) = (rect[0][0] + (i as f64 - 1.0) * step[0], rect[0][1] + (j as f64 - 1.0) * step[1]);
                let way = add(scale(frame.x, x), scale(frame.y, y));
                let far = norm(way);
                let (mut p, mut nn, mut st) = (p0, n0, start);
                if far > 1e-12 {
                    const N: usize = 4;
                    let h = far / N as f64;
                    let mut d = scale(way, 1.0 / far);
                    for _ in 0..N {
                        // Along the surface by h: the first try measured, the second corrected.
                        let (q, m, near) = sheet.foot(add(p, scale(d, h)), st);
                        let half = dot(nn, m).clamp(-1.0, 1.0).acos() / 2.0;
                        let arc = dist(p, q) * if half > 1e-6 { half / half.sin() } else { 1.0 };
                        let turned = if half > 1e-6 && half < 0.7 { (2.0 * half * h / arc.max(1e-12)).min(1.4).tan() / (2.0 * half).tan() } else { h / arc.max(1e-12) };
                        (p, nn, st) = { let _ = q; sheet.foot(add(p, scale(d, h * turned)), near) };
                        d = unit(sub(d, scale(nn, dot(d, nn))));
                    }
                }
                at.push(p);
            }
        }
        let up = if dot(frame.z, n0) < 0.0 { -1.0 } else { 1.0 };
        Wrap { lo: rect[0], step, n, at, up: up * dot(cross(frame.x, frame.y), n0).signum() }
    }

    /// The place of a point of the drawing.
    pub fn point(&self, l: Vec3) -> Vec3 {
        let cell = |k: usize| {
            let v = (l[k] - self.lo[k]) / self.step[k];
            let i = (v.floor().max(0.0) as usize).min(self.n - 1);
            (i, v - i as f64)
        };
        let ((i, x), (j, y)) = (cell(0), cell(1));
        // Smooth curves through the grid's points, and their directions.
        let w = |t: f64| [((2.0 - t) * t - 1.0) * t / 2.0, ((3.0 * t - 5.0) * t * t + 2.0) / 2.0, ((4.0 - 3.0 * t) * t + 1.0) * t / 2.0, (t - 1.0) * t * t / 2.0];
        let d = |t: f64| [((4.0 - 3.0 * t) * t - 1.0) / 2.0, (9.0 * t - 10.0) * t / 2.0, ((8.0 - 9.0 * t) * t + 1.0) / 2.0, (3.0 * t - 2.0) * t / 2.0];
        let mix = |a: [f64; 4], b: [f64; 4]| (0..4).fold([0.0; 3], |m, r| (0..4).fold(m, |m, c|
            add(m, scale(self.at[(i + r) * (self.n + 3) + j + c], a[r] * b[c]))));
        let p = mix(w(x), w(y));
        let n = unit(cross(mix(d(x), w(y)), mix(w(x), d(y))));
        add(p, scale(n, l[2] * self.up))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn circle(r: f64) -> Geo {
        Geo::Circle { center: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 0.0, 1.0], radius: r }
    }

    #[test]
    fn a_ring_rail_points_outward_and_measures_true() {
        let g = circle(10.0);
        let r = Rail::new(&|t| crate::eval_geo(&g, t), true, false, [0.0, 0.0, 1.0]).unwrap();
        assert!((r.length() - 20.0 * std::f64::consts::PI).abs() < 1e-3, "{}", r.length());
        for i in 0..200 {
            let f = r.frame(i as f64 * 0.7);
            assert!((norm(f.origin) - 10.0).abs() < 1e-8, "{:?}", f.origin);
            assert!(dist(f.z, unit(f.origin)) < 1e-5, "{:?} at {:?}", f.z, f.origin);
        }
        let s = r.closest([0.0, 3.0, 12.0]);
        assert!(dist(r.frame(s).origin, [0.0, 0.0, 10.0]) < 1e-6);
    }

    #[test]
    fn a_line_goes_on_past_its_ends() {
        let g = Geo::Line { start: [0.0; 3], end: [10.0, 0.0, 0.0] };
        let r = Rail::new(&|t| crate::eval_geo(&g, t), false, false, [0.0, 0.0, 1.0]).unwrap();
        for x in [-3.0, 0.0, 4.2, 10.0, 12.5] {
            assert!((r.closest([x, 2.0, 1.0]) - x).abs() < 1e-9, "{x}");
        }
        assert!(dist(r.frame(12.5).point([0.0, 2.0, 1.0]), [12.5, 2.0, 1.0]) < 1e-9);
    }

    #[test]
    fn a_sheet_gives_back_the_point_it_was_asked_for() {
        let flat = Geo::Surface { degree: [1, 1], size: [2, 2], weights: Vec::new(),
            points: vec![[0.0; 3], [0.0, 4.0, 0.0], [10.0, 0.0, 0.0], [10.0, 4.0, 0.0]],
            knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]] };
        let bent = Geo::Surface { degree: [2, 1], size: [3, 2], weights: Vec::new(),
            points: vec![[0.0; 3], [0.0, 4.0, 0.0], [5.0, 0.0, 6.0], [5.0, 4.0, 6.0], [10.0, 0.0, 0.0], [10.0, 4.0, 0.0]],
            knots: [vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]] };
        for g in [&flat, &bent] {
            for corner in [None, Some([10.0, 4.0, 0.0])] {
                let s = Sheet::of(g, None).unwrap().from_corner(corner);
                for p in [[3.0, 1.0, 0.5], [8.0, 3.5, 1.0], [-1.0, 2.0, -0.4], [5.0, 5.0, 3.3]] {
                    let q = s.point(s.local(p));
                    assert!(dist(p, q) < 1e-6, "{p:?} {q:?}");
                }
            }
        }
        let s = Sheet::of(&flat, None).unwrap().from_corner(Some([10.0, 4.0, 0.0]));
        assert!(dist(s.local([10.0, 4.0, 1.0]), [0.0, 0.0, 1.0]) < 1e-9);
    }

    #[test]
    fn a_drawing_wraps_over_the_top_of_a_ball() {
        // A half circle turned round z: the top of the ball is where all its lines meet.
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let arc = [([0.0, -1.0], 1.0), ([1.0, -1.0], w), ([1.0, 0.0], 1.0), ([1.0, 1.0], w), ([0.0, 1.0], 1.0)];
        let round = [([1.0, 0.0], 1.0), ([1.0, 1.0], w), ([0.0, 1.0], 1.0), ([-1.0, 1.0], w), ([-1.0, 0.0], 1.0),
            ([-1.0, -1.0], w), ([0.0, -1.0], 1.0), ([1.0, -1.0], w), ([1.0, 0.0], 1.0)];
        let (mut points, mut weights) = (Vec::new(), Vec::new());
        for (c, a) in round { for (q, b) in arc { points.push([5.0 * c[0] * q[0], 5.0 * c[1] * q[0], 5.0 * q[1]]); weights.push(a * b); } }
        let g = Geo::Surface { degree: [2, 2], size: [9, 5], points, weights, knots: [
            vec![0.0, 0.0, 0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0, 1.0], vec![0.0, 0.0, 0.0, 0.5, 0.5, 1.0, 1.0, 1.0]] };
        let sheet = Sheet::of(&g, None).unwrap();
        for top in [[0.0, 0.0, 5.0], [0.3, 0.0, (25.0f64 - 0.09).sqrt()], [4.0, 0.0, 3.0]] {
            let z = unit(top);
            let frame = Frame::new(top, z, [0.0, 1.0, 0.0]);
            let wrap = Wrap::new(&sheet, &frame, [[-2.0; 2], [2.0; 2]], 40);
            for (x, y, h) in [(0.0, 0.0, 1.0), (1.3, 0.0, 0.0), (-1.1, 1.7, 1.0), (2.0, 2.0, 0.5), (0.01, -0.02, 0.3)] {
                let long = f64::hypot(x, y);
                let dir = if long > 0.0 { scale(add(scale(frame.x, x), scale(frame.y, y)), 1.0 / long) } else { frame.x };
                let a = long / 5.0;
                let want = scale(add(scale(z, a.cos()), scale(dir, a.sin())), 5.0 + h);
                let got = wrap.point([x, y, h]);
                assert!(dist(want, got) < 2e-4, "{top:?} {x} {y} {h}: {got:?} not {want:?}");
            }
        }
    }
}
