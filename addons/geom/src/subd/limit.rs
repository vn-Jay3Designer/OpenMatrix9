// SPDX-License-Identifier: LGPL-2.1-or-later
//! The smooth (limit) surface of a cage as triangles, for placing things on it: stones,
//! prongs, beads. The cage is refined a few Catmull–Clark steps (with its creases) and every
//! point is then pushed onto the limit surface with the limit masks, so the triangles' corners
//! lie exactly on the surface the cage stands for, and each corner carries the surface normal
//! there. Between corners the normal is blended (Phong), so a stone dropped anywhere on the
//! surface faces the true smooth normal instead of a facet's.
//!
//! Limit masks (Halstead, Kass and DeRose, "Efficient, fair interpolation using Catmull–Clark
//! surfaces", SIGGRAPH 1993), on a cage of quads:
//! - smooth vertex of valence `n`: `(n² v + 4 Σ eᵢ + Σ fᵢ) / (n (n + 5))`, `eᵢ` the edge
//!   neighbours, `fᵢ` the diagonal corners of its quads;
//! - crease or open border (two sharp edges): `(a + 4 v + b) / 6`, the cubic B-spline rule;
//! - corner (its own sharpness, three or more sharp edges, or an open corner): `v`.
use super::sharp::{self, Sharpness};
use super::{Edge, Poly};
use om9_addon_abi::session::{Geo, Selected, SelectedMesh, Vec3, add, cross, dot, norm, scale, sub, unit};
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// Quads the refined cage may reach; the level is the highest that stays under it (1 to 4).
const MAX_QUADS: usize = 60_000;

/// Triangles on the limit surface and the unit surface normal at every vertex (consistently
/// oriented over each connected piece of the cage).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LimitMesh {
    pub mesh: SelectedMesh,
    pub normals: Vec<Vec3>,
    /// A closed object: its normals face out.
    pub closed: bool,
}

/// Catmull–Clark steps for a cage of `faces` faces: as fine as [`MAX_QUADS`] allows, 1 to 4.
pub fn levels_for(faces: usize) -> usize {
    let mut level = 1;
    let mut quads = faces.max(1).saturating_mul(4);
    while level < 4 && quads.saturating_mul(4) <= MAX_QUADS {
        quads *= 4;
        level += 1;
    }
    level
}

/// The limit surface of `p` (with sharpness `s`) after `levels` refinement steps (at least 1).
pub fn limit_mesh(p: &Poly, s: &Sharpness, levels: usize) -> LimitMesh {
    let oriented = p.oriented();
    let (fine, fs) = sharp::refine(&oriented, levels.max(1), s);
    let verts = limit_points(&fine, &fs);
    let mut triangles = Vec::with_capacity(fine.faces.len() * 2);
    for f in &fine.faces {
        match f.len() {
            0..=2 => {}
            4 => {
                // Split along the shorter diagonal of the limit quad.
                let d = |a: u32, b: u32| norm(sub(verts[a as usize], verts[b as usize]));
                if d(f[0], f[2]) <= d(f[1], f[3]) {
                    triangles.push([f[0], f[1], f[2]]);
                    triangles.push([f[0], f[2], f[3]]);
                } else {
                    triangles.push([f[0], f[1], f[3]]);
                    triangles.push([f[1], f[2], f[3]]);
                }
            }
            n => {
                for i in 1..n - 1 {
                    triangles.push([f[0], f[i], f[i + 1]]);
                }
            }
        }
    }
    let mut mesh = SelectedMesh { vertices: verts, triangles };
    let closed = fine.is_closed();
    // A closed object faces out.
    if closed && mesh.volume() < 0.0 {
        for t in &mut mesh.triangles {
            t.swap(1, 2);
        }
    }
    let mut normals = vertex_normals(&mesh);
    // Where the surface is smooth, the exact limit normal from the tangent masks.
    let mut vf: Vec<Vec<u32>> = vec![Vec::new(); fine.verts.len()];
    for (i, f) in fine.faces.iter().enumerate() {
        for &v in f {
            vf[v as usize].push(i as u32);
        }
    }
    for (v, n) in normals.iter_mut().enumerate() {
        if let Some(exact) = smooth_limit_normal(&fine, &fs, &vf[v], v as u32) {
            *n = if dot(exact, *n) < 0.0 { scale(exact, -1.0) } else { exact };
        }
    }
    LimitMesh { mesh, normals, closed }
}

/// Every point of a refined cage moved onto the limit surface.
pub fn limit_points(p: &Poly, s: &Sharpness) -> Vec<Vec3> {
    let n = p.verts.len();
    let ef = p.edge_faces();
    let mut ve: Vec<Vec<Edge>> = vec![Vec::new(); n];
    for e in ef.keys() {
        ve[e.0 as usize].push(*e);
        ve[e.1 as usize].push(*e);
    }
    let mut vf: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, f) in p.faces.iter().enumerate() {
        for &v in f {
            vf[v as usize].push(i);
        }
    }
    // Sharp for the limit: a border, or a crease that still holds at this level (what is left
    // below 1 blends away in the next step; it is taken as smooth).
    let sharp = |e: &Edge| ef[e].len() != 2 || s.edges.get(e).is_some_and(|k| *k >= 0.5);
    (0..n)
        .map(|v| {
            let pv = p.verts[v];
            let es = &ve[v];
            if es.is_empty() || vf[v].is_empty() {
                return pv;
            }
            let other = |e: &Edge| p.verts[if e.0 as usize == v { e.1 } else { e.0 } as usize];
            let sharp_es: Vec<&Edge> = es.iter().filter(|e| sharp(e)).collect();
            let own = s.verts.get(&(v as u32)).is_some_and(|k| *k >= 0.5);
            if own || sharp_es.len() >= 3 || (sharp_es.len() == 2 && vf[v].len() == 1) {
                return pv;
            }
            if sharp_es.len() == 2 {
                return scale(
                    add(add(other(sharp_es[0]), other(sharp_es[1])), scale(pv, 4.0)),
                    1.0 / 6.0,
                );
            }
            // Smooth: every face around it a quad (true after one step), as many faces as edges.
            let k = es.len();
            if vf[v].len() != k || vf[v].iter().any(|&f| p.faces[f].len() != 4) {
                return pv;
            }
            let mut sum_e = [0.0; 3];
            for e in es {
                sum_e = add(sum_e, other(e));
            }
            let mut sum_f = [0.0; 3];
            for &f in &vf[v] {
                let face = &p.faces[f];
                let at = face.iter().position(|&x| x as usize == v).unwrap_or(0);
                sum_f = add(sum_f, p.verts[face[(at + 2) % 4] as usize]);
            }
            let kf = k as f64;
            scale(
                add(add(scale(pv, kf * kf), scale(sum_e, 4.0)), sum_f),
                1.0 / (kf * (kf + 5.0)),
            )
        })
        .collect()
}

/// The exact limit normal at smooth interior vertex `v` of a refined, consistently wound quad
/// cage (Halstead et al.'s tangent masks), facing the side of its quads' winding. `None` on a
/// border, a crease, a corner or a non-quad neighbourhood.
fn smooth_limit_normal(p: &Poly, s: &Sharpness, around: &[u32], v: u32) -> Option<Vec3> {
    if s.verts.get(&v).is_some_and(|k| *k > 0.0) {
        return None;
    }
    // Each quad around v: (next, diagonal, previous) corner, keyed by next.
    let mut by_next: Vec<(u32, u32, u32)> = Vec::new();
    for f in around.iter().map(|&i| &p.faces[i as usize]) {
        if let Some(at) = f.iter().position(|&x| x == v) {
            if f.len() != 4 {
                return None;
            }
            by_next.push((f[(at + 1) % 4], f[(at + 2) % 4], f[(at + 3) % 4]));
        }
    }
    let n = by_next.len();
    if n < 3 {
        return None;
    }
    let mut ring = Vec::with_capacity(n);
    let mut cur = by_next[0];
    for _ in 0..n {
        ring.push(cur);
        let sharp = s.edges.get(&super::edge(v, cur.2)).is_some_and(|k| *k > 0.0);
        if sharp {
            return None;
        }
        // The quad across edge (v, previous) has that point as its next.
        cur = *by_next.iter().find(|q| q.0 == cur.2)?;
    }
    if cur != ring[0] {
        return None;
    }
    let pt = |i: u32| p.verts[i as usize];
    let k = n as f64;
    let w = std::f64::consts::TAU / k;
    let a = 1.0 + w.cos() + (w / 2.0).cos() * (2.0 * (9.0 + w.cos())).sqrt();
    let (mut t1, mut t2) = ([0.0; 3], [0.0; 3]);
    for (i, (e, d, _)) in ring.iter().enumerate() {
        let (c0, c1) = ((w * i as f64).cos(), (w * (i + 1) as f64).cos());
        let (s0, s1) = ((w * i as f64).sin(), (w * (i + 1) as f64).sin());
        t1 = add(t1, add(scale(pt(*e), a * c0), scale(pt(*d), c0 + c1)));
        t2 = add(t2, add(scale(pt(*e), a * s0), scale(pt(*d), s0 + s1)));
    }
    let nn = cross(t1, t2);
    (norm(nn) > 1e-30).then(|| unit(nn))
}

/// Unit vertex normals of a consistently wound mesh, each the area-weighted sum of its
/// triangles' normals (a vertex no triangle uses gets `[0, 0, 0]`).
pub fn vertex_normals(m: &SelectedMesh) -> Vec<Vec3> {
    let mut acc = vec![[0.0; 3]; m.vertices.len()];
    for t in &m.triangles {
        let [a, b, c] = t.map(|i| m.vertices[i as usize]);
        let n = cross(sub(b, a), sub(c, a));
        for &i in t {
            acc[i as usize] = add(acc[i as usize], n);
        }
    }
    acc.into_iter()
        .map(|n| if norm(n) > 1e-30 { unit(n) } else { [0.0; 3] })
        .collect()
}

/// The normal at barycentric `(u, v)` of triangle `t` (corner weights `1 − u − v`, `u`, `v`),
/// blended from the vertex normals and turned to the side of the facet normal `facet`.
pub fn blended_normal(normals: &[Vec3], t: [u32; 3], u: f64, v: f64, facet: Vec3) -> Vec3 {
    let w = [1.0 - u - v, u, v];
    let mut n = [0.0; 3];
    for k in 0..3 {
        let Some(nk) = normals.get(t[k] as usize) else { return facet };
        n = add(n, scale(*nk, w[k]));
    }
    if norm(n) < 1e-12 {
        return facet;
    }
    let n = unit(n);
    if dot(n, facet) < 0.0 { scale(n, -1.0) } else { n }
}

thread_local! {
    static LAST: RefCell<Option<(u64, Rc<LimitMesh>)>> = const { RefCell::new(None) };
}

/// The limit surface of an OM9 T-Spline cage ([`Geo::Cage`]) in its own (world) coordinates,
/// with its creases. The last one is kept, so a command that asks again on every mouse move
/// pays for it once. `None` for any other geometry.
pub fn cage_limit(g: &Geo) -> Option<Rc<LimitMesh>> {
    let Geo::Cage { vertices, faces, sharpness, .. } = g else { return None };
    let n = vertices.len() as u32;
    if faces.is_empty() || faces.iter().any(|f| f.len() < 3 || f.iter().any(|i| *i >= n)) {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in vertices {
        p.map(f64::to_bits).hash(&mut h);
    }
    faces.hash(&mut h);
    sharpness.as_ref().map(|v| v.to_string()).hash(&mut h);
    let key = h.finish();
    if let Some(hit) = LAST.with(|l| l.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, m)| m.clone())) {
        return Some(hit);
    }
    let p = Poly { verts: vertices.clone(), faces: faces.clone() };
    let s = sharpness.as_ref().map(|v| sharp::sharp_from_json(v, &p)).unwrap_or_default();
    let m = Rc::new(limit_mesh(&p, &s, levels_for(faces.len())));
    LAST.with(|l| *l.borrow_mut() = Some((key, m.clone())));
    Some(m)
}

/// A surface picked for placing things on (stones, prongs …), as triangles to drop onto. A
/// TSClay cage stands for its smooth limit surface, whatever it is shown as; anything else
/// is its triangles as the host sent them.
#[derive(Debug, Clone)]
pub enum PickedSurface<'a> {
    /// Triangles, with unit normals at their vertices when the surface is smooth.
    Mesh(&'a SelectedMesh, Option<&'a [Vec3]>),
    /// A cage's limit surface ([`cage_limit`]).
    Limit(Rc<LimitMesh>),
}

impl<'a> PickedSurface<'a> {
    /// The surface of a selected object: a cage's limit surface, or the object's triangles.
    pub fn of(s: &'a Selected) -> Option<PickedSurface<'a>> {
        if let Some(g) = &s.exact
            && let Some(m) = cage_limit(g)
        {
            return Some(Self::Limit(m));
        }
        s.mesh.as_ref().filter(|m| !m.triangles.is_empty()).map(|m| Self::Mesh(m, None))
    }

    pub fn mesh(&self) -> &SelectedMesh {
        match self {
            Self::Mesh(m, _) => m,
            Self::Limit(l) => &l.mesh,
        }
    }

    /// Unit normals at the vertices, for a smooth surface.
    pub fn normals(&self) -> Option<&[Vec3]> {
        match self {
            Self::Mesh(m, n) => n.filter(|n| n.len() == m.vertices.len()),
            Self::Limit(l) => Some(&l.normals),
        }
    }

    /// Dropping onto it along `axis` ([`crate::path::Target`]), with blended normals on a
    /// smooth surface.
    pub fn target(&self, axis: Vec3) -> Option<crate::path::Target<'_>> {
        match self.normals() {
            Some(n) => crate::path::Target::smooth(self.mesh(), axis, n),
            None => crate::path::Target::new(self.mesh(), axis),
        }
    }

    /// The nearest point to `p` and the unit normal there (turned toward `toward`, when
    /// given); on a smooth surface the normal is blended from the vertex normals.
    pub fn closest(&self, p: Vec3, toward: Option<Vec3>) -> Option<(Vec3, Vec3)> {
        let m = self.mesh();
        let mut best: Option<(f64, Vec3, Vec3, [u32; 3])> = None;
        for t in &m.triangles {
            let [a, b, c] = t.map(|i| m.vertices[i as usize]);
            let q = crate::sdf::closest_on_triangle(p, a, b, c);
            let d = norm(sub(p, q));
            if best.as_ref().is_none_or(|x| d < x.0) {
                let n = cross(sub(b, a), sub(c, a));
                if norm(n) > 1e-18 {
                    best = Some((d, q, unit(n), *t));
                }
            }
        }
        let (_, q, facet, t) = best?;
        let mut n = match self.normals() {
            Some(ns) => {
                let [a, b, c] = t.map(|i| m.vertices[i as usize]);
                let (u, v) = barycentric(q, a, b, c);
                blended_normal(ns, t, u, v, facet)
            }
            None => facet,
        };
        if let Some(t) = toward
            && dot(n, t) < 0.0
        {
            n = scale(n, -1.0);
        }
        Some((q, n))
    }
}

/// Barycentric `(u, v)` of `q` in triangle `abc` (the weights of `b` and `c`).
fn barycentric(q: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (f64, f64) {
    let (e1, e2, d) = (sub(b, a), sub(c, a), sub(q, a));
    let (d11, d12, d22) = (dot(e1, e1), dot(e1, e2), dot(e2, e2));
    let (d1, d2) = (dot(d, e1), dot(d, e2));
    let den = d11 * d22 - d12 * d12;
    if den.abs() < 1e-30 {
        return (0.0, 0.0);
    }
    ((d22 * d1 - d12 * d2) / den, (d11 * d2 - d12 * d1) / den)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subd::{box_cage, grid};

    /// A torus cage: `nu` rings of `nv` points (major radius `big`, tube radius `r`).
    fn torus(nu: usize, nv: usize, big: f64, r: f64) -> Poly {
        let rows: Vec<Vec<Vec3>> = (0..nu)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / nu as f64;
                (0..nv)
                    .map(|j| {
                        let b = std::f64::consts::TAU * j as f64 / nv as f64;
                        let rr = big + r * b.cos();
                        [rr * a.cos(), rr * a.sin(), r * b.sin()]
                    })
                    .collect()
            })
            .collect();
        grid(&rows, true, true)
    }

    #[test]
    fn limit_points_match_deep_refinement() {
        // Pushing level-2 points to the limit lands where many more steps converge.
        let p = box_cage([-5.0, -5.0, -5.0], [5.0, 5.0, 5.0], [2, 2, 2]);
        let s = Sharpness::default();
        let (l2, s2) = sharp::refine(&p, 2, &s);
        let lim = limit_points(&l2, &s2);
        let deep = sharp::subdivide(&p, 7, &s);
        // Vertex v of a level keeps index v at every later level.
        for (v, q) in lim.iter().enumerate() {
            let d = norm(sub(*q, deep.verts[v]));
            assert!(d < 2e-3, "vertex {v}: {d}");
            // Not the refined point itself: the limit mask moved it.
        }
        let moved = (0..l2.verts.len()).map(|v| norm(sub(lim[v], l2.verts[v]))).fold(0.0, f64::max);
        assert!(moved > 1e-2, "limit projection must move points ({moved})");
    }

    #[test]
    fn torus_limit_normals_match_a_much_finer_surface() {
        // The normals at level 2 agree with the ones a level-4 limit surface has at the same
        // points (vertex v of a level keeps index v), and all face the same side.
        let p = torus(16, 8, 10.0, 1.5);
        let coarse = limit_mesh(&p, &Sharpness::default(), 2);
        let fine = limit_mesh(&p, &Sharpness::default(), 4);
        let mut worst: f64 = 0.0;
        for (v, n) in coarse.normals.iter().enumerate() {
            assert!(norm(sub(coarse.mesh.vertices[v], fine.mesh.vertices[v])) < 1e-9);
            worst = worst.max(dot(*n, fine.normals[v]).clamp(-1.0, 1.0).acos().to_degrees());
        }
        assert!(worst < 0.01, "worst normal error {worst} degrees");
        // Facets of the level-2 mesh alone would be off by up to half a facet's turn.
        let outward = coarse
            .mesh
            .vertices
            .iter()
            .zip(&coarse.normals)
            .map(|(q, n)| dot(sub(*q, scale(unit([q[0], q[1], 0.0]), 10.0)), *n) > 0.0)
            .collect::<Vec<_>>();
        assert!(outward.iter().all(|s| *s == outward[0]), "normals flip between faces");
    }

    #[test]
    fn hard_crease_stays_on_its_curve() {
        // A flat grid with its border creased: the border's limit is its B-spline curve, the
        // open corners stay put.
        let rows: Vec<Vec<Vec3>> =
            (0..4).map(|i| (0..4).map(|j| [j as f64, i as f64, 0.0]).collect()).collect();
        let p = grid(&rows, false, false);
        let m = limit_mesh(&p, &Sharpness::default(), 2);
        assert!(m.mesh.vertices.iter().any(|q| norm(sub(*q, [0.0, 0.0, 0.0])) < 1e-12));
        assert!(m.normals.iter().all(|n| n[2].abs() > 0.999));
    }

    #[test]
    fn cage_limit_is_cached_and_reads_sharpness() {
        let p = box_cage([0.0; 3], [4.0; 3], [1, 1, 1]);
        let g = Geo::Cage {
            name: String::new(),
            vertices: p.verts.clone(),
            faces: p.faces.clone(),
            sharpness: None,
            smooth: true,
            layer: None,
        };
        let a = cage_limit(&g).unwrap();
        let b = cage_limit(&g).unwrap();
        assert!(Rc::ptr_eq(&a, &b));
        assert!(a.closed);
        // Closed: every normal points away from the centre, whichever way the cage is wound.
        for (q, n) in a.mesh.vertices.iter().zip(&a.normals) {
            assert!(dot(sub(*q, [2.0; 3]), *n) > 0.0);
        }
        let mut flipped = p.clone();
        for f in &mut flipped.faces {
            f.reverse();
        }
        let m = limit_mesh(&flipped, &Sharpness::default(), 2);
        for (q, n) in m.mesh.vertices.iter().zip(&m.normals) {
            assert!(dot(sub(*q, [2.0; 3]), *n) > 0.0);
        }
        assert_eq!(levels_for(6), 4);
        assert_eq!(levels_for(100_000), 1);
    }
}
