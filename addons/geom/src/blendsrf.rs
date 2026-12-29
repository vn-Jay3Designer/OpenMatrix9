// SPDX-License-Identifier: LGPL-2.1-or-later
//! Rhino 5 BlendSrf between two surface edges, with Position / Tangency / Curvature
//! continuity at each and a bulge per side.
//!
//! The edges are matched by arc length. At each place the section is a Bézier curve
//! (quintic up to Curvature, degree 9 for G3 / G4): its ends are the edge points; with
//! Tangency its first derivative continues the isoparametric curve crossing the edge (scaled
//! by the bulge); with Curvature, G3 and G4 its second, third and fourth derivatives do too
//! (the crossing curve reparameterised by the same speed), so curvature and its rates of
//! change across the edge match. Stations are refined until the surface is within the
//! tolerance of these sections; the edges themselves are met at every station.
#![allow(clippy::needless_range_loop, clippy::too_many_arguments)]
use crate::exact::{H, Nc};
use crate::nurbs::Srf;
use crate::sweep::{Swept, fit_stations};
use om9_addon_abi::session::{Geo, Vec3, add, dist, scale, sub};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Continuity {
    Position,
    Tangency,
    Curvature,
    /// G3: the rate of change of curvature matches too.
    G3,
    /// G4: and its rate of change.
    G4,
}

impl Continuity {
    /// How many derivatives across the edge are matched.
    pub fn order(self) -> usize {
        match self {
            Continuity::Position => 0,
            Continuity::Tangency => 1,
            Continuity::Curvature => 2,
            Continuity::G3 => 3,
            Continuity::G4 => 4,
        }
    }
}

/// An edge of a surface: the parameter direction that ends there (0: u, 1: v) and the end.
#[derive(Debug, Clone, Copy)]
pub struct Edge {
    pub dir: usize,
    pub at_end: bool,
}

/// Point and outward derivatives (1st to 4th) of the crossing isoparametric curve at place
/// `t` (0..1) along the edge.
fn crossing_n(s: &Srf, e: Edge, t: f64) -> (Vec3, [Vec3; 4]) {
    let at = |x: f64| -> Vec3 {
        // x: distance in from the edge along the crossing parameter (0 at the edge).
        let a = if e.at_end { 1.0 - x } else { x };
        if e.dir == 0 { s.at_st(a, t) } else { s.at_st(t, a) }
    };
    // One-sided differences (second order) inward; the step grows with the order (rounding
    // error ~ ε/hᵏ). Outward = (−1)ᵏ inward.
    let diff = |h: f64, w: &[f64], div: f64| -> Vec3 {
        let pts: Vec<Vec3> = (0..w.len()).map(|i| at(i as f64 * h)).collect();
        std::array::from_fn(|k| w.iter().zip(&pts).map(|(c, p)| c * p[k]).sum::<f64>() / div)
    };
    let (h1, h3, h4) = (1e-4, 2e-3, 1e-2);
    let d1 = scale(diff(h1, &[-3.0, 4.0, -1.0], 2.0 * h1), -1.0);
    let d2 = diff(h1, &[2.0, -5.0, 4.0, -1.0], h1 * h1);
    let d3 = scale(diff(h3, &[-5.0, 18.0, -24.0, 14.0, -3.0], 2.0 * h3 * h3 * h3), -1.0);
    let d4 = diff(h4, &[3.0, -14.0, 26.0, -24.0, 11.0, -2.0], h4 * h4 * h4 * h4);
    (at(0.0), [d1, d2, d3, d4])
}

/// The first `k + 1` Bézier points from an end `p` (degree `n`) whose derivatives along the
/// section are `d[j]` (j = 1..k); the rest (up to index `upto`) along the chord to `q`.
fn end_points(n: usize, p: Vec3, q: Vec3, d: &[Vec3; 4], k: usize, upto: usize) -> Vec<Vec3> {
    let falling = |j: usize| -> f64 { (0..j).map(|i| (n - i) as f64).product() };
    let binom = |a: usize, b: usize| -> f64 { (0..b).map(|i| (a - i) as f64 / (i + 1) as f64).product() };
    let mut pts = vec![p];
    for j in 1..=upto {
        if j <= k {
            // Δʲ P0 = d_j / (n (n−1) … (n−j+1));  P_j = Δʲ − Σ_{i<j} (−1)^{j−i} C(j,i) P_i.
            let delta = scale(d[j - 1], 1.0 / falling(j));
            let mut pj = delta;
            for i in 0..j {
                let c = binom(j, i) * if (j - i) % 2 == 0 { 1.0 } else { -1.0 };
                pj = sub(pj, scale(pts[i], c));
            }
            pts.push(pj);
        } else {
            pts.push(add(p, scale(sub(q, p), j as f64 / n as f64)));
        }
    }
    pts
}

/// A run of trim edges as one side of a blend: at every place the surface behind it is
/// followed square to the edge, away from the material.
pub struct Trim<'a> {
    parts: Vec<TrimPart<'a>>,
}

struct TrimPart<'a> {
    srf: Srf<'a>,
    curve: Nc,
    dom: (f64, f64),
    /// Places of the curve on the surface, evenly along its parameter.
    st: Vec<(f64, f64)>,
    /// +1 when (tangent × normal) points away from the material.
    out: f64,
    closed: [bool; 2],
}

impl<'a> Trim<'a> {
    /// `parts`: a face from [`crate::edges::faces`], and the curve of its outline, in the order
    /// and direction the side runs.
    pub fn new(parts: &[(&'a Geo, Nc)]) -> Result<Trim<'a>, String> {
        let mut out = Vec::new();
        for (face, curve) in parts {
            let Geo::Trimmed { surface, loops, .. } = face else { return Err("the edge is not on a surface".into()) };
            let srf = Srf::of(surface).ok_or("not a NURBS surface")?;
            let same = |a: Vec3, b: Vec3| dist(a, b) < 1e-6;
            let closed = [
                [0.13, 0.5, 0.87].iter().all(|&t| same(srf.at_st(0.0, t), srf.at_st(1.0, t))),
                [0.13, 0.5, 0.87].iter().all(|&s| same(srf.at_st(s, 0.0), srf.at_st(s, 1.0))),
            ];
            let dom = crate::edges::domain(curve);
            let st = (0..=64).map(|i| srf.closest_st(curve.eval(dom.0 + (dom.1 - dom.0) * i as f64 / 64.0))).collect();
            let mut part = TrimPart { srf, curve: curve.clone(), dom, st, out: 1.0, closed };
            // Which side is material: a step to each side of the edge, tested in the outline.
            let outline: Vec<Vec<(f64, f64)>> = loops.iter().flatten().filter_map(Nc::from_geo).map(|c| {
                let (a, b) = crate::edges::domain(&c);
                (0..=48).map(|i| part.srf.closest_st(c.eval(a + (b - a) * i as f64 / 48.0))).collect()
            }).collect();
            let mut vote = 0i32;
            for t in [0.31, 0.5, 0.69] {
                let (_, (s0, t0), (a, b), _) = part.square(t);
                let big = a.abs().max(b.abs()).max(1e-300);
                let (a, b) = (a / big * 0.01, b / big * 0.01);
                let (plus, minus) = (part.material(&outline, s0 + a, t0 + b), part.material(&outline, s0 - a, t0 - b));
                vote += i32::from(minus) - i32::from(plus);
            }
            if vote < 0 { part.out = -1.0; }
            out.push(part);
        }
        if out.is_empty() { return Err("no edge".into()); }
        Ok(Trim { parts: out })
    }

    fn crossing_n(&self, t: f64) -> (Vec3, [Vec3; 4]) {
        let n = self.parts.len() as f64;
        let k = ((t * n).floor().max(0.0) as usize).min(self.parts.len() - 1);
        self.parts[k].crossing_n(t * n - k as f64)
    }
}

impl TrimPart<'_> {
    /// At `t` (0..1) of the edge: the point, its place on the surface, the direction in the
    /// surface's parameters that leaves the edge squarely (1 mm), and the same in space.
    fn square(&self, t: f64) -> (Vec3, (f64, f64), (f64, f64), Vec3) {
        use om9_addon_abi::session::{cross, dot, unit};
        let at = |t: f64| self.curve.eval(self.dom.0 + (self.dom.1 - self.dom.0) * t);
        let p = at(t);
        let near = self.st[((t * 64.0).round() as usize).min(64)];
        let (s, v) = self.srf.closest_st_near(p, near.0, near.1);
        let h = 1e-5;
        let tan = sub(at((t + h).min(1.0)), at((t - h).max(0.0)));
        let d = |ds: f64, dv: f64| {
            let (a, b) = ((s - ds, v - dv), (s + ds, v + dv));
            let (a, b) = ((a.0.max(0.0), a.1.max(0.0)), (b.0.min(1.0), b.1.min(1.0)));
            scale(sub(self.srf.at_st(b.0, b.1), self.srf.at_st(a.0, a.1)), 1.0 / ((b.0 - a.0) + (b.1 - a.1)).max(1e-300))
        };
        let (su, sv) = (d(h, 0.0), d(0.0, h));
        let dir = scale(unit(cross(unit(tan), unit(cross(su, sv)))), self.out);
        let (e, f, g) = (dot(su, su), dot(su, sv), dot(sv, sv));
        let (x, y) = (dot(dir, su), dot(dir, sv));
        let det = (e * g - f * f).max(1e-300);
        (p, (s, v), ((x * g - y * f) / det, (y * e - x * f) / det), dir)
    }

    fn place(&self, s: f64, t: f64) -> Vec3 {
        let hold = |x: f64, closed: bool| if closed { x.rem_euclid(1.0) } else { x.clamp(0.0, 1.0) };
        self.srf.at_st(hold(s, self.closed[0]), hold(t, self.closed[1]))
    }

    /// Even-odd along the open direction of the surface, so a seam does not matter.
    fn material(&self, outline: &[Vec<(f64, f64)>], s: f64, t: f64) -> bool {
        let along_s = self.closed[1] && !self.closed[0];
        let turn = |p: (f64, f64)| if along_s { (p.1, p.0) } else { p };
        let round = if along_s { self.closed[1] } else { self.closed[0] };
        let (x, y) = turn((s, t));
        if y < 0.0 || y > 1.0 || (!round && !(0.0..=1.0).contains(&x)) { return false; }
        let mut odd = false;
        for l in outline {
            for w in l.windows(2) {
                let (a, b) = (turn(w[0]), turn(w[1]));
                let near = |v: f64| { let d = v - x; if round { d - d.round() } else { d } };
                let (mut da, mut db) = (near(a.0), near(b.0));
                // The short way round the seam.
                if round && (da - db).abs() > 0.5 { if da.abs() > db.abs() { da -= (da - db).round(); } else { db -= (db - da).round(); } }
                if (da > 0.0) != (db > 0.0) && a.1 + (b.1 - a.1) * (-da) / (db - da) > y { odd = !odd; }
            }
        }
        odd
    }

    fn crossing_n(&self, t: f64) -> (Vec3, [Vec3; 4]) {
        let (p, (s, v), (a, b), _) = self.square(t);
        // One unit of the crossing parameter: the whole surface in its longer direction.
        let k = 1.0 / a.abs().max(b.abs()).max(1e-300);
        let (a, b) = (a * k, b * k);
        // Outward steps; inward where the surface ends at the edge.
        let far = 6e-2;
        let fits = |x: f64, d: f64, closed: bool| closed || (-1e-12..=1.0 + 1e-12).contains(&(x + d * far));
        let way = if fits(s, a, self.closed[0]) && fits(v, b, self.closed[1]) { 1.0 } else { -1.0 };
        let at = |x: f64| if x == 0.0 { p } else { self.place(s + a * x, v + b * x) };
        (p, differences(&at, way))
    }
}

/// The first four derivatives of `at` at 0, from one side (`way` 1 or −1).
fn differences(at: &dyn Fn(f64) -> Vec3, way: f64) -> [Vec3; 4] {
    let diff = |h: f64, w: &[f64], div: f64| -> Vec3 {
        let pts: Vec<Vec3> = (0..w.len()).map(|i| at(i as f64 * h * way)).collect();
        std::array::from_fn(|k| w.iter().zip(&pts).map(|(c, p)| c * p[k]).sum::<f64>() / div)
    };
    let (h1, h3, h4) = (1e-4, 2e-3, 1e-2);
    [
        scale(diff(h1, &[-3.0, 4.0, -1.0], 2.0 * h1), way),
        diff(h1, &[2.0, -5.0, 4.0, -1.0], h1 * h1),
        scale(diff(h3, &[-5.0, 18.0, -24.0, 14.0, -3.0], 2.0 * h3 * h3 * h3), way),
        diff(h4, &[3.0, -14.0, 26.0, -24.0, 11.0, -2.0], h4 * h4 * h4 * h4),
    ]
}

/// One side of a blend: a whole edge of an untrimmed surface, or trim edges.
pub enum Side<'a> {
    Whole(Srf<'a>, Edge),
    Trim(Trim<'a>),
}

impl<'a> Side<'a> {
    pub fn whole(g: &'a Geo, e: Edge) -> Result<Side<'a>, String> {
        Ok(Side::Whole(Srf::of(g).ok_or("not a NURBS surface")?, e))
    }
    /// Point and outward derivatives of the surface across the edge at place `t` (0..1).
    pub fn crossing_n(&self, t: f64) -> (Vec3, [Vec3; 4]) {
        match self {
            Side::Whole(s, e) => crossing_n(s, *e, t),
            Side::Trim(c) => c.crossing_n(t),
        }
    }
    pub fn point(&self, t: f64) -> Vec3 {
        match self {
            Side::Whole(s, e) => {
                let a = if e.at_end { 1.0 } else { 0.0 };
                if e.dir == 0 { s.at_st(a, t) } else { s.at_st(t, a) }
            }
            Side::Trim(c) => {
                let n = c.parts.len() as f64;
                let k = ((t * n).floor().max(0.0) as usize).min(c.parts.len() - 1);
                let p = &c.parts[k];
                p.curve.eval(p.dom.0 + (p.dom.1 - p.dom.0) * (t * n - k as f64))
            }
        }
    }
    /// Position, unit outward derivative, unit edge tangent.
    pub fn grip_frame(&self, t: f64) -> (Vec3, Vec3, Vec3) {
        use om9_addon_abi::session::unit;
        let (p, d) = self.crossing_n(t);
        (p, unit(d[0]), unit(sub(self.point((t + 1e-5).min(1.0)), self.point((t - 1e-5).max(0.0)))))
    }
    /// Where one segment ends and the next begins.
    fn joints(&self) -> Vec<f64> {
        match self { Side::Trim(c) => (1..c.parts.len()).map(|i| i as f64 / c.parts.len() as f64).collect(), _ => Vec::new() }
    }
}

/// The edge as points along its arc length (for matching the two edges).
pub struct EdgeArc {
    t: Vec<f64>,
    s: Vec<f64>,
}

impl EdgeArc {
    pub fn of(side: &Side) -> EdgeArc {
        let n = 256;
        let (mut t, mut s) = (vec![0.0], vec![0.0]);
        let mut prev = side.point(0.0);
        let mut run = 0.0;
        for i in 1..=n {
            let x = i as f64 / n as f64;
            let p = side.point(x);
            run += dist(p, prev);
            prev = p;
            t.push(x);
            s.push(run);
        }
        let total = run.max(1e-300);
        s.iter_mut().for_each(|v| *v /= total);
        EdgeArc { t, s }
    }
    pub fn s_of(&self, t: f64) -> f64 {
        let i = self.t.partition_point(|v| *v <= t).clamp(1, self.t.len() - 1) - 1;
        let f = ((t - self.t[i]) / (self.t[i + 1] - self.t[i]).max(1e-300)).clamp(0.0, 1.0);
        self.s[i] + (self.s[i + 1] - self.s[i]) * f
    }
    pub fn t_of(&self, s: f64) -> f64 {
        let i = self.s.partition_point(|v| *v <= s).clamp(1, self.s.len() - 1) - 1;
        let f = ((s - self.s[i]) / (self.s[i + 1] - self.s[i]).max(1e-300)).clamp(0.0, 1.0);
        self.t[i] + (self.t[i + 1] - self.t[i]) * f
    }
}

/// Rhino 5 BlendSrf between edge `e1` of `g1` and edge `e2` of `g2`.
pub fn blend(
    g1: &Geo,
    e1: Edge,
    c1: Continuity,
    bulge1: f64,
    g2: &Geo,
    e2: Edge,
    c2: Continuity,
    bulge2: f64,
    tol: f64,
) -> Result<Swept, String> {
    blend_sides(&Side::whole(g1, e1)?, c1, bulge1, &Side::whole(g2, e2)?, c2, bulge2, tol, [0.0; 2])
}

/// How the second edge runs beside the first: turned round, and for closed ones where along it
/// (0..1 of its length) the first one's start lies.
pub fn beside(one: &Side, two: &Side, arc1: &EdgeArc, arc2: &EdgeArc) -> (bool, f64) {
    let ring = |s: &Side| dist(s.point(0.0), s.point(1.0)) < 1e-5;
    let far = |flip: bool, shift: f64| -> f64 {
        (0..=16).map(|i| {
            let u = i as f64 / 16.0;
            let v = shift + if flip { 1.0 - u } else { u };
            let v = if shift > 0.0 { v.rem_euclid(1.0) } else { v };
            dist(one.point(arc1.t_of(u)), two.point(arc2.t_of(v))).powi(2)
        }).sum()
    };
    let shifts = if ring(one) && ring(two) { 96 } else { 1 };
    [false, true].into_iter().flat_map(|f| (0..shifts).map(move |i| (f, i as f64 / shifts as f64)))
        .min_by(|a, b| far(a.0, a.1).total_cmp(&far(b.0, b.1))).unwrap_or((false, 0.0))
}

/// [`blend`] between any two sides, trimmed or not. `skew` turns the crossing directions along the
/// edge while keeping them in its tangent plane.
pub fn blend_sides(one: &Side, c1: Continuity, bulge1: f64, two: &Side, c2: Continuity, bulge2: f64, tol: f64, skew: [f64; 2]) -> Result<Swept, String> {
    // Run the second edge the way the first runs (shorter cross connections).
    let (arc1, arc2) = (EdgeArc::of(one), EdgeArc::of(two));
    let (flip, shift) = beside(one, two, &arc1, &arc2);
    let over = |u: f64| {
        let v = shift + if flip { 1.0 - u } else { u };
        if shift > 0.0 { v.rem_euclid(1.0) } else { v }
    };
    let high = c1.order().max(c2.order()) > 2;
    let n = if high { 9 } else { 5 };
    let half = (n - 1) / 2; // points set from each end: 0..=half (quintic: 0..=2, degree 9: 0..=4)
    let placed = |u: f64| -> Vec<H> {
        let t1 = arc1.t_of(u);
        let t2 = arc2.t_of(over(u));
        let (p, mut dp) = one.crossing_n(t1);
        let (q, mut dq) = two.crossing_n(t2);
        for (side, t, d, k) in [(one, t1, &mut dp, skew[0]), (two, t2, &mut dq, skew[1])] {
            if k != 0.0 {
                let (_, _, tangent) = side.grip_frame(t);
                d[0] = add(d[0], scale(tangent, k * om9_addon_abi::session::norm(d[0])));
            }
        }
        let gap = dist(p, q).max(1e-9);
        // Speed: the crossing curve sped up to λ = bulge·gap/|d1| (its length scale the gap);
        // the k-th derivative along the section is λᵏ d_k, from each end inwards.
        let norm = |v: Vec3| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-300);
        let (l1, l2) = (bulge1 * gap / norm(dp[0]), bulge2 * gap / norm(dq[0]));
        let sp: [Vec3; 4] = std::array::from_fn(|k| scale(dp[k], l1.powi(k as i32 + 1)));
        let sq: [Vec3; 4] = std::array::from_fn(|k| scale(dq[k], l2.powi(k as i32 + 1)));
        let a = end_points(n, p, q, &sp, c1.order(), half);
        let b = end_points(n, q, p, &sq, c2.order(), half);
        let mut pts = a;
        pts.extend(b.into_iter().rev());
        pts.iter().map(|x| [x[0], x[1], x[2], 1.0]).collect()
    };
    let mut knots = vec![0.0; n + 1];
    knots.extend(vec![1.0; n + 1]);
    // A station where the edges' own segments meet.
    let mut at: Vec<f64> = one.joints().into_iter().map(|t| arc1.s_of(t)).collect();
    at.extend(two.joints().into_iter().map(|t| {
        let v = arc2.s_of(t) - shift;
        (if flip { 1.0 - v } else { v }).rem_euclid(1.0)
    }));
    let ring = |s: &Side| dist(s.point(0.0), s.point(1.0)) < 1e-5;
    let wrap = ring(one) && ring(two) && matches!((one, two), (Side::Trim(_), _) | (_, Side::Trim(_)));
    fit_stations(&placed, 0.0, 1.0, wrap, at, n, &knots, tol, 400)
}

#[cfg(test)]
mod tests {
    use super::*;
    use om9_addon_abi::session::{cross, norm, unit};

    fn plane(o: Vec3, u: Vec3, v: Vec3) -> Geo {
        Geo::Surface {
            degree: [1, 1],
            size: [2, 2],
            points: vec![o, add(o, v), add(o, u), add(add(o, u), v)],
            weights: vec![1.0; 4],
            knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
        }
    }

    fn eval(sw: &Swept, u: f64, v: f64) -> Vec3 {
        let row: Vec<H> = (0..sw.rows[0].len())
            .map(|j| Nc { degree: sw.degree[0], points: sw.rows.iter().map(|r| r[j]).collect(), knots: sw.knots[0].clone() }.eval_h(u))
            .collect();
        Nc { degree: sw.degree[1], points: row, knots: sw.knots[1].clone() }.eval(v)
    }

    #[test]
    fn blend_meets_both_edges_tangent() {
        // Two flat strips: z = 0 for x in 0..4 and z = 2 for x in 6..10 (y 0..5); blend the
        // edge x = 4 of the first to the edge x = 6 of the second.
        let a = plane([0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 5.0, 0.0]);
        let b = plane([6.0, 0.0, 2.0], [4.0, 0.0, 0.0], [0.0, 5.0, 0.0]);
        for c in [Continuity::Tangency, Continuity::Curvature] {
            let s = blend(&a, Edge { dir: 0, at_end: true }, c, 1.0, &b, Edge { dir: 0, at_end: false }, c, 1.0, 0.001).unwrap();
            for i in 0..=10 {
                let u = i as f64 / 10.0;
                let (p, q) = (eval(&s, u, 0.0), eval(&s, u, 1.0));
                assert!((p[0] - 4.0).abs() < 1e-9 && p[2].abs() < 1e-9, "{p:?}");
                assert!((q[0] - 6.0).abs() < 1e-9 && (q[2] - 2.0).abs() < 1e-9, "{q:?}");
                // Tangent: leaves flat (no z slope) at both ends.
                let (p2, q2) = (eval(&s, u, 1e-4), eval(&s, u, 1.0 - 1e-4));
                assert!(((p2[2] - p[2]) / (p2[0] - p[0])).abs() < 1e-3, "flat start");
                assert!(((q[2] - q2[2]) / (q[0] - q2[0])).abs() < 1e-3, "flat end");
            }
            let _ = (cross([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), norm([1.0; 3]), unit([1.0; 3]));
        }
    }

    /// The rounded-off end of a flat strip and the rim of a tube, both trim edges: the blend
    /// lies on both edges and leaves them along their surfaces.
    #[test]
    fn trim_edges_blend_square_to_the_edge() {
        let circle = |o: Vec3, r: f64| Geo::Circle { center: o, x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], radius: r };
        // A plate with a round hole of radius 3 at z = 0 and a disc of radius 2 at z = 4.
        let plate = |z: f64| plane([-10.0, -10.0, z], [20.0, 0.0, 0.0], [0.0, 20.0, 0.0]);
        let edge = |g: &Geo| Nc::from_geo(g).unwrap();
        let p0 = plate(0.0);
        let holed = Geo::Trimmed { surface: Box::new(p0.clone()), display: None,
            loops: vec![crate::pocket::boundary(&Srf::of(&p0).unwrap()), vec![circle([0.0; 3], 3.0)]] };
        let disc = Geo::Trimmed { surface: Box::new(plate(4.0)), display: None, loops: vec![vec![circle([0.0, 0.0, 4.0], 2.0)]] };
        let a = Side::Trim(Trim::new(&[(&holed, edge(&circle([0.0; 3], 3.0)))]).unwrap());
        let b = Side::Trim(Trim::new(&[(&disc, edge(&circle([0.0, 0.0, 4.0], 2.0)).reversed())]).unwrap());
        // Away from the material: into the hole, and out from the disc.
        assert!(a.crossing_n(0.0).1[0][0] < 0.0 && b.crossing_n(0.0).1[0][0] > 0.0, "{:?} {:?}", a.crossing_n(0.0), b.crossing_n(0.0));
        let sw = blend_sides(&a, Continuity::Curvature, 1.0, &b, Continuity::Tangency, 1.0, 1e-3, [0.0; 2]).unwrap();
        for i in 0..=24 {
            let u = sw.knots[0][0] + (sw.knots[0][sw.knots[0].len() - 1] - sw.knots[0][0]) * i as f64 / 24.0;
            let (p, q) = (eval(&sw, u, 0.0), eval(&sw, u, 1.0));
            assert!((p[0].hypot(p[1]) - 3.0).abs() < 2e-3 && p[2].abs() < 1e-6, "{p:?}");
            assert!((q[0].hypot(q[1]) - 2.0).abs() < 2e-3 && (q[2] - 4.0).abs() < 1e-6, "{q:?}");
            assert!(dist([p[0] / 3.0, p[1] / 3.0, 0.0], [q[0] / 2.0, q[1] / 2.0, 0.0]) < 0.05, "not twisted: {p:?} {q:?}");
            let p2 = eval(&sw, u, 1e-3);
            assert!((p2[2] - p[2]).abs() < 1e-3 * dist(p, p2), "leaves flat");
        }
    }

    /// G3 / G4: along each section the k-th derivative at the edge is λᵏ times the crossing
    /// curve's (k up to 3 / 4) — the surface carried on with the same speed — on curved
    /// strips z = 0.05x³ (third derivative 0.3) and its copy turned round.
    #[test]
    fn g3_and_g4_carry_the_higher_derivatives() {
        // z = 0.05 x³ over x 0..4 as an exact cubic Bézier in u; y 0..5 linear in v.
        let cubic = |x0: f64, sgn: f64, z0: f64| -> Geo {
            let f = |x: f64| z0 + sgn * 0.05 * (x - x0).powi(3);
            // Bézier points of the cubic y = f over [x0, x0+4]: power to Bernstein.
            let (a, b, c, d) = (f(x0), 0.0, 0.0, 0.05 * sgn * 64.0);
            let _ = (b, c);
            let zs = [a, a, a, a + d];
            let xs = [x0, x0 + 4.0 / 3.0, x0 + 8.0 / 3.0, x0 + 4.0];
            let mut points = Vec::new();
            for i in 0..4 {
                for y in [0.0, 5.0] {
                    points.push([xs[i], y, zs[i]]);
                }
            }
            Geo::Surface { degree: [3, 1], size: [4, 2], points, weights: vec![1.0; 8], knots: [vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]] }
        };
        let a = cubic(0.0, 1.0, 0.0);
        let b = cubic(7.0, -1.0, 6.0);
        let sa = Srf::of(&a).unwrap();
        // Check the patch is z = 0.05x³.
        let p = sa.at_st(0.5, 0.5);
        assert!((p[2] - 0.05 * p[0].powi(3)).abs() < 1e-12, "{p:?}");
        for (c, k) in [(Continuity::G3, 3usize), (Continuity::G4, 4)] {
            let sw = blend(&a, Edge { dir: 0, at_end: true }, c, 1.0, &b, Edge { dir: 0, at_end: false }, c, 1.0, 1e-6).unwrap();
            assert_eq!(sw.degree[1], 9);
            for u in [0.25, 0.5] {
                // Section derivatives at v = 0, exactly: the section is one degree-9 polynomial
                // in v, so its power coefficients from 10 samples give dʲ/dvʲ = j!·a_j.
                let m = 10;
                let vs: Vec<f64> = (0..m).map(|i| i as f64 / (m - 1) as f64).collect();
                let samples: Vec<Vec3> = vs.iter().map(|v| eval(&sw, u, *v)).collect();
                let coef = |q: usize| -> Vec<f64> {
                    // Solve the Vandermonde system by Gaussian elimination.
                    let mut a: Vec<Vec<f64>> = vs.iter().zip(&samples).map(|(v, p)| {
                        let mut row: Vec<f64> = (0..m).map(|k| v.powi(k as i32)).collect();
                        row.push(p[q]);
                        row
                    }).collect();
                    for c in 0..m {
                        let piv = (c..m).max_by(|x, y| a[*x][c].abs().total_cmp(&a[*y][c].abs())).unwrap();
                        a.swap(c, piv);
                        for r in 0..m {
                            if r != c {
                                let f = a[r][c] / a[c][c];
                                for k in c..=m {
                                    a[r][k] -= f * a[c][k];
                                }
                            }
                        }
                    }
                    (0..m).map(|c| a[c][m] / a[c][c]).collect()
                };
                let cs = [coef(0), coef(1), coef(2)];
                let dv = |j: usize| -> Vec3 {
                    let f: f64 = (1..=j + 1).map(|i| i as f64).product();
                    std::array::from_fn(|q| cs[q][j + 1] * f)
                };
                // The strip's crossing curve, outward from x = 4 in its own parameter w
                // (x = 4 + 4w): first (4, 0, 0.6x²), second (0, 0, 4.8x), third (0, 0, 19.2),
                // fourth 0; the section is C(λv): its j-th derivative is λʲ times C's.
                let x = 4.0;
                let c = [[4.0, 0.0, 0.6 * x * x], [0.0, 0.0, 4.8 * x], [0.0, 0.0, 19.2], [0.0; 3]];
                let lam = norm(dv(0)) / norm(c[0]);
                let want: Vec<Vec3> = c.iter().enumerate().map(|(j, w)| scale(*w, lam.powi(j as i32 + 1))).collect();
                for j in 0..k {
                    let got = dv(j);
                    let tolj = [1e-6, 1e-5, 1e-3, 1e-2][j] * (1.0 + norm(want[j]));
                    assert!(dist(got, want[j]) < tolj, "{c:?} u {u} d{}: {got:?} vs {:?}", j + 1, want[j]);
                }
            }
        }
    }
}
