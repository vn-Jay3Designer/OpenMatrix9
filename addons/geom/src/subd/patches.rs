// SPDX-License-Identifier: LGPL-2.1-or-later
//! A smoothed cage as exact NURBS surfaces.
//!
//! Every quad of the refined cage is one bicubic Bezier patch made with the masks of Loop and
//! Schaefer ("Approximating Catmull–Clark Subdivision Surfaces with Bicubic Patches", ACM TOG
//! 2008). Around ordinary points that patch is the limit surface itself; next to an
//! extraordinary point it lies on the surface at its corners and stays close in between.
//! Neighbours have their edge curve in common, so the patches close without a gap.
//!
//! Patches that run on smoothly are joined into one surface each, as large as they go without
//! a side of one surface meeting the corner of another: lines run from every extraordinary
//! point, crease end and corner to the next one, and one surface fills each field between them.
use super::sharp::{Sharpness, step};
use super::{Edge, Poly, edge, limit::limit_points};
use om9_addon_abi::session::{Geo, Vec3, add, scale, sub};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// Quads the refined cage may have.
const MAX_QUADS: usize = 60_000;
/// Surfaces one body may become; a Boolean of more would take minutes.
const MAX_SURFACES: usize = 6_000;

/// Steps an edge stays sharp for that make it a crease for good.
const SHARP_STEPS: f64 = 6.0;

/// Bezier points of one patch, `[i][j]` with `i` from corner 0 to 1 and `j` from corner 0 to 3.
type Patch = [[Vec3; 4]; 4];

/// The smooth limit surface of cage `p` with sharpness `s`, as surfaces that meet edge to edge.
pub fn limit_surfaces(p: &Poly, s: &Sharpness) -> Result<Vec<Geo>, String> {
    let (p, s) = refined(p, s)?;
    let cage = Net::new(&p, &s);
    let patches: Vec<Patch> = (0..p.faces.len()).map(|f| cage.patch(f)).collect();
    let mut cuts = cage.cuts();
    let fields = loop {
        match cage.fields(&cuts) {
            Ok(fields) => break fields,
            // A field that runs round the body (or has no corner) gets one more line through it.
            Err(at) => {
                let before = cuts.len();
                cage.lines_from(at, &mut cuts);
                if cuts.len() == before {
                    cuts = cage.ef.keys().copied().collect();
                }
            }
        }
    };
    if fields.len() > MAX_SURFACES {
        return Err(format!("this body would become {} surfaces: lower its Subdivision Level first", fields.len()));
    }
    Ok(fields.iter().map(|field| surface(field, &patches)).collect())
}

/// The cage with every face a quad, no crease about to fade, and at most one extraordinary
/// point to a quad: what the patch masks are made for.
fn refined(p: &Poly, s: &Sharpness) -> Result<(Poly, Sharpness), String> {
    let mut p = p.oriented();
    let mut s = s.clone();
    if p.faces.is_empty() {
        return Err("this body has no faces".into());
    }
    if p.edge_faces().values().any(|faces| faces.len() > 2) {
        return Err("three or more faces meet at one edge".into());
    }
    // Sharp for this many steps leaves a rounding of a hundredth of a cage edge: a crease.
    for k in s.edges.values_mut().chain(s.verts.values_mut()).filter(|k| **k >= SHARP_STEPS) {
        *k = f64::INFINITY;
    }
    loop {
        let quads = p.faces.iter().all(|face| face.len() == 4);
        let fading = s.edges.values().chain(s.verts.values()).any(|k| *k > 0.0 && k.is_finite());
        if quads && !fading {
            let mut valence = vec![0_usize; p.verts.len()];
            let mut open = vec![false; p.verts.len()];
            for (e, faces) in p.edge_faces() {
                for v in [e.0, e.1] {
                    valence[v as usize] += 1;
                    open[v as usize] |= faces.len() == 1;
                }
            }
            let odd = |v: &&u32| !open[**v as usize] && valence[**v as usize] != 4;
            if p.faces.iter().all(|face| face.iter().filter(odd).count() <= 1) {
                break;
            }
        }
        if p.faces.len() * 4 > MAX_QUADS && quads && fading {
            // The rounding still to come is smaller than one of the many quads: an edge.
            for k in s.edges.values_mut().chain(s.verts.values_mut()).filter(|k| k.is_finite()) {
                *k = if *k >= 0.5 { f64::INFINITY } else { 0.0 };
            }
            continue;
        }
        if p.faces.len() * 4 > MAX_QUADS {
            return Err("this cage has too many faces to convert".into());
        }
        (p, s) = step(&p, &s);
    }
    Ok((p, s))
}

struct Net<'a> {
    p: &'a Poly,
    s: &'a Sharpness,
    ef: BTreeMap<Edge, Vec<usize>>,
    /// The faces round each point.
    vf: Vec<Vec<usize>>,
    /// The edges at each point.
    ve: Vec<Vec<Edge>>,
    limit: Vec<Vec3>,
}

/// A rectangle of faces, row by row; each face with the corner that comes first in it.
type Field = Vec<Vec<(usize, usize)>>;

impl<'a> Net<'a> {
    fn new(p: &'a Poly, s: &'a Sharpness) -> Self {
        let ef = p.edge_faces();
        let (mut vf, mut ve) = (vec![Vec::new(); p.verts.len()], vec![Vec::new(); p.verts.len()]);
        for (f, face) in p.faces.iter().enumerate() {
            for v in face {
                vf[*v as usize].push(f);
            }
        }
        for e in ef.keys() {
            ve[e.0 as usize].push(*e);
            ve[e.1 as usize].push(*e);
        }
        Self { p, s, ef, vf, ve, limit: limit_points(p, s) }
    }

    fn at(&self, v: u32) -> Vec3 {
        self.p.verts[v as usize]
    }
    fn corner(&self, f: usize, v: u32) -> usize {
        self.p.faces[f].iter().position(|have| *have == v).unwrap_or(0)
    }
    fn vert(&self, f: usize, corner: usize) -> u32 {
        self.p.faces[f][corner % 4]
    }
    fn sharp(&self, e: Edge) -> bool {
        self.ef.get(&e).is_none_or(|faces| faces.len() != 2) || self.s.edges.get(&e).is_some_and(|k| *k >= 0.5)
    }
    fn sharp_at(&self, v: u32) -> usize {
        self.ve[v as usize].iter().filter(|e| self.sharp(**e)).count()
    }
    fn held(&self, v: u32) -> bool {
        self.s.verts.get(&v).is_some_and(|k| *k >= 0.5)
    }

    /// The Bezier point inside face `f` next to its corner `v`.
    fn inner(&self, f: usize, v: u32) -> Vec3 {
        let c = self.corner(f, v);
        let n = if self.held(v) {
            4.0
        } else if self.sharp_at(v) < 2 {
            self.vf[v as usize].len() as f64
        } else {
            // Beside a crease only the faces up to it count, as if they went on behind it.
            (2 * self.side(f, v)).max(4) as f64
        };
        let sides = add(self.at(self.vert(f, c + 1)), self.at(self.vert(f, c + 3)));
        let sum = add(add(scale(self.at(v), n), scale(sides, 2.0)), self.at(self.vert(f, c + 2)));
        scale(sum, 1.0 / (n + 5.0))
    }

    /// How many faces round `v` lie on the same side of its creases as `f`.
    fn side(&self, f: usize, v: u32) -> usize {
        let mut seen = HashSet::from([f]);
        let mut open = vec![f];
        while let Some(f) = open.pop() {
            let c = self.corner(f, v);
            for e in [edge(v, self.vert(f, c + 1)), edge(v, self.vert(f, c + 3))] {
                if self.sharp(e) {
                    continue;
                }
                for g in &self.ef[&e] {
                    if seen.insert(*g) {
                        open.push(*g);
                    }
                }
            }
        }
        seen.len()
    }

    /// The Bezier point on edge `v`–`w` next to `v`.
    fn along(&self, v: u32, w: u32) -> Vec3 {
        let e = edge(v, w);
        if self.sharp(e) && (self.held(v) || self.sharp_at(v) >= 2) {
            return scale(add(scale(self.at(v), 2.0), self.at(w)), 1.0 / 3.0);
        }
        let faces = &self.ef[&e];
        let sum = faces.iter().fold([0.0; 3], |sum, f| add(sum, self.inner(*f, v)));
        scale(sum, 1.0 / faces.len() as f64)
    }

    fn patch(&self, f: usize) -> Patch {
        let v = [0, 1, 2, 3].map(|c| self.vert(f, c));
        let limit = v.map(|v| self.limit[v as usize]);
        let inner = v.map(|v| self.inner(f, v));
        let on = |a: usize, b: usize| self.along(v[a], v[b]);
        [
            [limit[0], on(0, 3), on(3, 0), limit[3]],
            [on(0, 1), inner[0], inner[3], on(3, 2)],
            [on(1, 0), inner[1], inner[2], on(2, 3)],
            [limit[1], on(1, 2), on(2, 1), limit[2]],
        ]
    }

    /// The edge that goes straight on from `e` through `v`: at an ordinary point.
    fn onward(&self, e: Edge, v: u32) -> Option<Edge> {
        let around = &self.ve[v as usize];
        if around.len() != 4 || self.vf[v as usize].len() != 4 {
            return None;
        }
        let beside = &self.ef[&e];
        around.iter().copied().find(|other| self.ef[other].iter().all(|f| !beside.contains(f)))
    }

    /// Whether the surface cannot run on through `v` in both directions.
    fn stops(&self, v: u32) -> bool {
        let sharp: Vec<Edge> = self.ve[v as usize].iter().copied().filter(|e| self.sharp(*e)).collect();
        let open = self.ve[v as usize].iter().any(|e| self.ef[e].len() == 1);
        if open {
            return sharp.len() != 2 || self.vf[v as usize].len() != 2;
        }
        self.ve[v as usize].len() != 4
            || self.held(v)
            || match sharp.as_slice() {
                [] => false,
                [a, b] => self.onward(*a, v) != Some(*b),
                _ => true,
            }
    }

    /// The lines between surfaces: the creases, and from every point where the surface stops
    /// running on, along all its edges to the next such point.
    fn cuts(&self) -> HashSet<Edge> {
        let mut cuts: HashSet<Edge> = self.ef.keys().copied().filter(|e| self.sharp(*e)).collect();
        for v in 0..self.p.verts.len() as u32 {
            if self.stops(v) {
                self.lines_from(v, &mut cuts);
            }
        }
        cuts
    }

    fn lines_from(&self, v: u32, cuts: &mut HashSet<Edge>) {
        for first in &self.ve[v as usize] {
            let (mut e, mut at) = (*first, v);
            let mut walked = HashSet::new();
            while walked.insert(e) {
                cuts.insert(e);
                at = if e.0 == at { e.1 } else { e.0 };
                if self.stops(at) {
                    break;
                }
                match self.onward(e, at) {
                    Some(next) => e = next,
                    None => break,
                }
            }
        }
    }

    /// The face across side `c` (corner `c` to `c + 1`) of face `f`, with the corner of it that
    /// lies at corner `c + 1` of `f`, when the surface runs on there.
    fn across(&self, f: usize, c: usize, cuts: &HashSet<Edge>) -> Option<(usize, usize)> {
        let (a, b) = (self.vert(f, c), self.vert(f, c + 1));
        let e = edge(a, b);
        if cuts.contains(&e) {
            return None;
        }
        let g = *self.ef[&e].iter().find(|g| **g != f)?;
        let at = self.corner(g, b);
        // Wound alike, the other face runs along the edge the other way.
        (self.vert(g, at + 1) == a).then_some((g, at))
    }

    /// The rectangles between the lines. `Err` names a point to run more lines from: a field
    /// without corners goes round the body.
    fn fields(&self, cuts: &HashSet<Edge>) -> Result<Vec<Field>, u32> {
        let mut done = vec![false; self.p.faces.len()];
        let mut fields = Vec::new();
        for seed in 0..self.p.faces.len() {
            if done[seed] {
                continue;
            }
            let mut part = vec![seed];
            let mut have = HashSet::from([seed]);
            let mut next = 0;
            while next < part.len() {
                for c in 0..4 {
                    if let Some((g, _)) = self.across(part[next], c, cuts)
                        && have.insert(g)
                    {
                        part.push(g);
                    }
                }
                next += 1;
            }
            let cut = |f: usize, c: usize| cuts.contains(&edge(self.vert(f, c), self.vert(f, c + 1)));
            let start = part.iter().find_map(|f| (0..4).find(|c| cut(*f, (*c + 3) % 4) && cut(*f, *c)).map(|c| (*f, c)));
            let Some(start) = start else {
                // Halfway round from a point on its border, or anywhere on a body without one.
                let border = part.iter().flat_map(|f| (0..4).map(move |c| (*f, c))).filter(|(f, c)| cut(*f, *c));
                let points: BTreeSet<u32> = border.map(|(f, c)| self.vert(f, c)).collect();
                return Err(points.first().copied().unwrap_or_else(|| self.vert(part[0], 0)));
            };
            // Corner 0 of the first face is the corner of the field; `i` runs to corner 1.
            let mut field: Field = Vec::new();
            let mut row = Some(start);
            while let Some(first) = row {
                let mut faces = vec![first];
                while let Some((g, at)) = self.across(faces[faces.len() - 1].0, faces[faces.len() - 1].1 + 1, cuts) {
                    // Side 1–2 of the last face is side 0–3 of the next: its corner 3 lies there.
                    if faces.len() > part.len() {
                        break;
                    }
                    faces.push((g, (at + 1) % 4));
                }
                // Side 3–2 of the first face is side 0–1 of the one above it.
                row = self.across(first.0, first.1 + 2, cuts).map(|(g, at)| (g, at));
                field.push(faces);
                if field.len() > part.len() {
                    break;
                }
            }
            let wide = field[0].len();
            let mut all: Vec<usize> = field.iter().flatten().map(|(f, _)| *f).collect();
            all.sort_unstable();
            all.dedup();
            if field.iter().any(|row| row.len() != wide) || all.len() != part.len() || wide * field.len() != part.len() {
                return Err(self.vert(start.0, start.1 + 2));
            }
            // A field whose two ends are one line is a tube: a surface that meets itself gives
            // the solid a seam, so it is halved.
            let last = field[0][wide - 1];
            let (left, right) = (edge(self.vert(start.0, start.1), self.vert(start.0, start.1 + 3)), edge(self.vert(last.0, last.1 + 1), self.vert(last.0, last.1 + 2)));
            let top = field[field.len() - 1][0];
            let (low, high) = (edge(self.vert(start.0, start.1), self.vert(start.0, start.1 + 1)), edge(self.vert(top.0, top.1 + 2), self.vert(top.0, top.1 + 3)));
            if left == right && wide > 1 {
                let (f, c) = field[0][wide / 2];
                return Err(self.vert(f, c));
            }
            if low == high && field.len() > 1 {
                let (f, c) = field[field.len() / 2][0];
                return Err(self.vert(f, c));
            }
            for f in part {
                done[f] = true;
            }
            fields.push(field);
        }
        Ok(fields)
    }
}

/// The Bezier points of `patch` with corner `first` as its corner 0.
fn turned(patch: &Patch, first: usize) -> Patch {
    let mut out = *patch;
    for _ in 0..first % 4 {
        // Corner 1 becomes corner 0: i runs along the old j, j back along the old i.
        out = std::array::from_fn(|i| std::array::from_fn(|j| out[3 - j][i]));
    }
    out
}

/// Bezier pieces end to end as one cubic: a simple knot where they run on with the same
/// curvature on every line, a double knot where only the tangent does.
struct Joined {
    knots: Vec<f64>,
    simple: Vec<bool>,
}

impl Joined {
    fn new(lines: &[Vec<Vec3>]) -> Self {
        let pieces = lines[0].len() / 4;
        let size = lines.iter().flatten().zip(lines.iter().flatten().skip(1)).map(|(a, b)| length(sub(*a, *b))).fold(0.0, f64::max);
        let simple: Vec<bool> = (1..pieces)
            .map(|k| {
                lines.iter().all(|line| {
                    let (a, b) = (&line[4 * k - 4..4 * k], &line[4 * k..4 * k + 4]);
                    let before = sub(scale(a[2], 2.0), a[1]);
                    let after = sub(scale(b[1], 2.0), b[2]);
                    length(sub(before, after)) <= 1.0e-9 * (1.0 + size)
                })
            })
            .collect();
        let mut knots = vec![0.0; 4];
        for (k, simple) in simple.iter().enumerate() {
            knots.extend(std::iter::repeat_n((k + 1) as f64, if *simple { 1 } else { 2 }));
        }
        knots.extend([pieces as f64; 4]);
        Self { knots, simple }
    }

    fn poles(&self, line: &[Vec3]) -> Vec<Vec3> {
        let mut out = vec![line[0], line[1]];
        for (k, simple) in self.simple.iter().enumerate() {
            let (before, after) = (line[4 * k + 2], line[4 * k + 5]);
            if *simple {
                out.push(sub(scale(before, 2.0), line[4 * k + 1]));
            } else {
                out.extend([before, after]);
            }
        }
        out.extend([line[line.len() - 2], line[line.len() - 1]]);
        // Between two simple knots a piece adds no pole of its own; next to a double one it
        // keeps the point on that side, which the loop above has written.
        out
    }
}

fn length(a: Vec3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn surface(field: &Field, patches: &[Patch]) -> Geo {
    let (wide, high) = (field[0].len(), field.len());
    let turned: Vec<Vec<Patch>> = field.iter().map(|row| row.iter().map(|(f, c)| turned(&patches[*f], *c)).collect()).collect();
    // net[i][j]: all Bezier points, i across the faces of a row, j up the rows.
    let net: Vec<Vec<Vec3>> = (0..4 * wide).map(|i| (0..4 * high).map(|j| turned[j / 4][i / 4][i % 4][j % 4]).collect()).collect();
    let across: Vec<Vec<Vec3>> = (0..4 * high).map(|j| net.iter().map(|line| line[j]).collect()).collect();
    let (u, v) = (Joined::new(&across), Joined::new(&net));
    // First every line of the net along v, then across.
    let rows: Vec<Vec<Vec3>> = net.iter().map(|line| v.poles(line)).collect();
    let count = rows[0].len();
    let columns: Vec<Vec<Vec3>> = (0..count).map(|k| u.poles(&rows.iter().map(|row| row[k]).collect::<Vec<_>>())).collect();
    let size = [columns[0].len(), count];
    let points = (0..size[0]).flat_map(|i| columns.iter().map(move |column| column[i])).collect();
    Geo::Surface { degree: [3, 3], size, points, weights: Vec::new(), knots: [u.knots, v.knots] }
}

/// How the surfaces of one body meet, for tests: the ends of every side with how often it occurs.
#[cfg(test)]
fn sides(surfaces: &[Geo]) -> std::collections::HashMap<[[i64; 3]; 2], usize> {
    let mut out = std::collections::HashMap::new();
    let key = |p: Vec3| p.map(|x| (x * 1.0e6).round() as i64);
    for surface in surfaces {
        let Geo::Surface { size: [nu, nv], points, .. } = surface else { continue };
        let at = |i: usize, j: usize| key(points[i * nv + j]);
        let corners = [at(0, 0), at(nu - 1, 0), at(nu - 1, nv - 1), at(0, nv - 1)];
        for k in 0..4 {
            let mut side = [corners[k], corners[(k + 1) % 4]];
            side.sort_unstable();
            *out.entry(side).or_default() += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::limit::limit_mesh;
    use super::super::{box_cage, grid};
    use super::*;

    fn eval(surface: &Geo, u: f64, v: f64) -> Vec3 {
        let Geo::Surface { size: [_, nv], points, knots, .. } = surface else { panic!("a surface") };
        let end = |knots: &[f64]| knots[knots.len() - 1];
        let line = |net: &[Vec3], knots: &[f64], t: f64| crate::eval(3, net, &vec![1.0; net.len()], knots, t * end(knots));
        let row: Vec<Vec3> = points.chunks(*nv).map(|row| line(row, &knots[1], v)).collect();
        line(&row, &knots[0], u)
    }

    /// Farthest a point of the surfaces lies from the finely divided cage.
    fn off(surfaces: &[Geo], p: &Poly, s: &Sharpness) -> f64 {
        let fine = limit_mesh(p, s, 5);
        let mut worst = 0.0_f64;
        for surface in surfaces {
            for i in 0..=6 {
                for j in 0..=6 {
                    let q = eval(surface, i as f64 / 6.0, j as f64 / 6.0);
                    let near = fine.mesh.vertices.iter().map(|a| length(sub(*a, q))).fold(f64::INFINITY, f64::min);
                    worst = worst.max(near);
                }
            }
        }
        worst
    }

    #[test]
    fn a_torus_cage_becomes_four_exact_surfaces() {
        let rows: Vec<Vec<Vec3>> = (0..16)
            .map(|i| {
                let (s, c) = (std::f64::consts::TAU * i as f64 / 16.0).sin_cos();
                (0..8)
                    .map(|j| {
                        let (t, d) = (std::f64::consts::TAU * j as f64 / 8.0).sin_cos();
                        [(9.0 + 1.5 * d) * c, (9.0 + 1.5 * d) * s, 1.5 * t]
                    })
                    .collect()
            })
            .collect();
        let cage = grid(&rows, true, true);
        let surfaces = limit_surfaces(&cage, &Sharpness::default()).unwrap();
        assert_eq!(surfaces.len(), 4);
        // Both halves of a circle have the same two ends.
        assert!(sides(&surfaces).values().all(|n| *n == 4));
    }

    #[test]
    fn a_box_cage_is_closed_and_lies_on_the_smooth_body() {
        let cage = box_cage([0.0; 3], [5.0, 5.0, 5.0], [2, 2, 2]);
        let surfaces = limit_surfaces(&cage, &Sharpness::default()).unwrap();
        assert!(sides(&surfaces).values().all(|n| *n == 2), "{} surfaces", surfaces.len());
        let far = off(&surfaces, &cage, &Sharpness::default());
        assert!(far < 0.08, "{far}: the points of the fine cage are 0.05 mm apart");
    }

    #[test]
    fn creases_stay_edges_and_borders_stay_borders() {
        let cage = box_cage([0.0; 3], [4.0, 4.0, 4.0], [1, 1, 1]);
        let hard = Sharpness::hard(cage.edge_faces().into_keys());
        let surfaces = limit_surfaces(&cage, &hard).unwrap();
        assert_eq!(surfaces.len(), 6, "a box with hard edges keeps six sides");
        assert!(sides(&surfaces).values().all(|n| *n == 2));
        let sheet = grid(&(0..5).map(|i| (0..4).map(|j| [i as f64, j as f64, 0.1 * (i * j) as f64]).collect()).collect::<Vec<_>>(), false, false);
        let surfaces = limit_surfaces(&sheet, &Sharpness::default()).unwrap();
        assert_eq!(surfaces.len(), 1);
        assert_eq!(eval(&surfaces[0], 0.0, 0.0), [0.0; 3]);
    }
}
