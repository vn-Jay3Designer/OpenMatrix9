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
    let (fine, fs) = sharp::refine(&p.oriented(), levels.max(1), s);
    let verts = limit_points(&fine, &fs);
    limit_of(&fine, &fs, verts)
}

/// The limit surface of `p` for a file to make the piece from: every corner on the surface, no
/// facet farther than `tolerance` from it, and at most `angle` radians between facets along an
/// edge. Flat parts get few triangles and tight curves many: each quad of the cage is split only
/// where it has to be, and a quad beside a finer one takes in its neighbour's points, so a closed
/// cage gives a closed mesh (facing out). The cage is refined to at most `max_quads` quads.
pub fn limit_mesh_within(p: &Poly, s: &Sharpness, tolerance: f64, angle: f64, max_quads: usize) -> SelectedMesh {
    // Quads of every step. Point `v` of a step is point `v` of all later ones, and the four
    // children of quad `f` are `4 f + k` in the next step, laid out
    // `[corner k, middle of edge k, middle of the quad, middle of edge k - 1]`.
    let (mut fine, mut sharpness) = sharp::refine(&p.oriented(), 1, s);
    let mut steps: Vec<Vec<Vec<u32>>> = Vec::new();
    let (verts, coarse_enough) = loop {
        let (next, left) = sharp::refine(&fine, 1, &sharpness);
        steps.push(std::mem::replace(&mut fine, next).faces);
        sharpness = left;
        let verts = limit_points(&fine, &sharpness);
        // The bulge over a quad of the last step but one: a quarter of it is left on the last.
        let quads = &steps[steps.len() - 1];
        let bends = |f: usize, scale: f64| bends(&verts, &quads[f], &fine.faces[4 * f..4 * f + 4], tolerance * scale, angle * scale.sqrt());
        let done = (0..quads.len()).all(|f| !bends(f, 4.0));
        if done || fine.faces.len().saturating_mul(4) > max_quads {
            let fits: Vec<bool> = (0..quads.len()).map(|f| !bends(f, 1.0)).collect();
            break (verts, fits);
        }
    };
    let closed = fine.is_closed();
    steps.push(std::mem::take(&mut fine.faces));
    // From the finest step up: a quad stays whole when it fits and none of its children is split.
    let mut whole = vec![Vec::new(); steps.len()];
    let last = steps.len() - 1;
    whole[last] = vec![true; steps[last].len()];
    whole[last - 1] = coarse_enough;
    for k in (0..last - 1).rev() {
        whole[k] = (0..steps[k].len())
            .map(|f| (4 * f..4 * f + 4).all(|c| whole[k + 1][c])
                && !bends(&verts, &steps[k][f], &steps[k + 1][4 * f..4 * f + 4], tolerance, angle))
            .collect();
    }
    // The quads to draw, the points at their corners, and where an edge was halved.
    let mut leaves: Vec<(usize, usize)> = Vec::new();
    let mut used = vec![false; verts.len()];
    let mut halves = std::collections::HashMap::<Edge, u32>::new();
    let mut open: Vec<(usize, usize)> = (0..steps[0].len()).map(|f| (0, f)).collect();
    while let Some((k, f)) = open.pop() {
        if whole[k][f] {
            for &v in &steps[k][f] {
                used[v as usize] = true;
            }
            leaves.push((k, f));
            continue;
        }
        for c in 0..4 {
            let corner = steps[k][f][c];
            let child = &steps[k + 1][4 * f + c];
            halves.insert(super::edge(corner, steps[k][f][(c + 1) % 4]), child[1]);
            open.push((k + 1, 4 * f + c));
        }
    }
    let mut mesh = SelectedMesh::default();
    let mut index = vec![u32::MAX; verts.len()];
    let mut out = |v: u32, mesh: &mut SelectedMesh| {
        let slot = &mut index[v as usize];
        if *slot == u32::MAX {
            *slot = mesh.vertices.len() as u32;
            mesh.vertices.push(verts[v as usize]);
        }
        *slot
    };
    let mut outline = Vec::new();
    for (k, f) in leaves {
        let quad = &steps[k][f];
        outline.clear();
        for c in 0..4 {
            outline.push(quad[c]);
            edge_points(quad[c], quad[(c + 1) % 4], &halves, &used, &mut outline);
        }
        let ids: Vec<u32> = outline.iter().map(|&v| out(v, &mut mesh)).collect();
        if let [a, b, c, d] = ids[..] {
            let at = |i: usize| verts[quad[i] as usize];
            if norm(sub(at(0), at(2))) <= norm(sub(at(1), at(3))) {
                mesh.triangles.extend([[a, b, c], [a, c, d]]);
            } else {
                mesh.triangles.extend([[a, b, d], [b, c, d]]);
            }
        } else {
            // A neighbour is finer: a fan from the middle of the quad reaches every point.
            let middle = out(steps[k + 1][4 * f][2], &mut mesh);
            for i in 0..ids.len() {
                mesh.triangles.push([ids[i], ids[(i + 1) % ids.len()], middle]);
            }
        }
    }
    if closed && mesh.volume() < 0.0 {
        for t in &mut mesh.triangles {
            t.swap(1, 2);
        }
    }
    mesh
}

/// A quad drawn flat would miss the surface by more than `tolerance`, or leave more than `angle`
/// between its edges and the next ones; its four children tell where the surface runs.
fn bends(verts: &[Vec3], quad: &[u32], children: &[Vec<u32>], tolerance: f64, angle: f64) -> bool {
    let at = |v: u32| verts[v as usize];
    let off = |m: Vec3, a: Vec3, b: Vec3| {
        let (d, chord) = (sub(m, scale(add(a, b), 0.5)), sub(b, a));
        let l = norm(chord);
        // Sliding along the chord is no error.
        let d = if l > 0.0 { sub(d, scale(chord, dot(d, chord) / (l * l))) } else { d };
        (norm(d), l)
    };
    for c in 0..4 {
        let (d, l) = off(at(children[c][1]), at(quad[c]), at(quad[(c + 1) % 4]));
        // An arc of sagitta d over a chord l turns by 8 d / l. A turn too small to see is none.
        if d > tolerance || (l > 4.0 * tolerance && 8.0 * d > angle * l) {
            return true;
        }
    }
    let (p, middle) = (|i: usize| at(quad[i]), at(children[0][2]));
    let (a, b) = if norm(sub(p(0), p(2))) <= norm(sub(p(1), p(3))) { (p(0), p(2)) } else { (p(1), p(3)) };
    off(middle, a, b).0 > tolerance
}

/// The points finer neighbours put on the edge from `a` to `b`, in order.
fn edge_points(a: u32, b: u32, halves: &std::collections::HashMap<Edge, u32>, used: &[bool], out: &mut Vec<u32>) {
    let Some(&m) = halves.get(&super::edge(a, b)) else { return };
    if !used[m as usize] {
        return;
    }
    edge_points(a, m, halves, used, out);
    out.push(m);
    edge_points(m, b, halves, used, out);
}

/// Triangles and normals of a refined cage whose points already moved to `verts` on the limit.
fn limit_of(fine: &Poly, fs: &Sharpness, verts: Vec<Vec3>) -> LimitMesh {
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
        if let Some(exact) = smooth_limit_normal(fine, fs, &vf[v], v as u32) {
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
    static SMOOTH: RefCell<Option<(u64, Rc<LimitMesh>)>> = const { RefCell::new(None) };
}

/// Facets meeting at more than this angle meet at an edge of the object (kept sharp).
const SHARP_EDGE: f64 = 30.0;

/// An object's triangles with smooth normals: at each corner of a triangle, the average of
/// the facets around that point that bend less than [`SHARP_EDGE`] from it. A point on an edge
/// of the object is split in one per side, so each face stays smooth up to its edges and
/// the edges stay sharp. The last one is kept, as for [`cage_limit`].
pub fn smooth_mesh(m: &SelectedMesh) -> Rc<LimitMesh> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in &m.vertices {
        p.map(f64::to_bits).hash(&mut h);
    }
    m.triangles.hash(&mut h);
    let key = h.finish();
    if let Some(hit) = SMOOTH.with(|l| l.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, m)| m.clone())) {
        return hit;
    }
    let facet: Vec<Vec3> = m
        .triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| m.vertices[i as usize]);
            cross(sub(b, a), sub(c, a))
        })
        .collect();
    let mut around: Vec<Vec<u32>> = vec![Vec::new(); m.vertices.len()];
    for (i, t) in m.triangles.iter().enumerate() {
        for &v in t {
            if let Some(a) = around.get_mut(v as usize) {
                a.push(i as u32);
            }
        }
    }
    let cos = SHARP_EDGE.to_radians().cos();
    let (mut vertices, mut normals, mut triangles) = (Vec::new(), Vec::new(), Vec::new());
    let mut made: std::collections::HashMap<(u32, [u64; 3]), u32> = std::collections::HashMap::new();
    for (i, t) in m.triangles.iter().enumerate() {
        // A facet with no area has no side to take: it is left out.
        if !(norm(facet[i]) > 1e-30) {
            continue;
        }
        let own = unit(facet[i]);
        let mut corner = [0u32; 3];
        for (k, &v) in t.iter().enumerate() {
            // Weighted by the facet's angle at the point, over the facets on this side.
            let sum = around[v as usize]
                .iter()
                .filter(|&&f| norm(facet[f as usize]) > 1e-30 && dot(unit(facet[f as usize]), own) >= cos)
                .map(|&f| {
                    let tri = m.triangles[f as usize];
                    let at = tri.iter().position(|&x| x == v).unwrap_or(0);
                    let p0 = m.vertices[v as usize];
                    let e1 = unit(sub(m.vertices[tri[(at + 1) % 3] as usize], p0));
                    let e2 = unit(sub(m.vertices[tri[(at + 2) % 3] as usize], p0));
                    scale(unit(facet[f as usize]), dot(e1, e2).clamp(-1.0, 1.0).acos())
                })
                .fold([0.0; 3], add);
            let n = if norm(sum) > 1e-30 { unit(sum) } else { own };
            let q = n.map(|x| (x * 1e6).round() as i64 as u64);
            corner[k] = *made.entry((v, q)).or_insert_with(|| {
                vertices.push(m.vertices[v as usize]);
                normals.push(n);
                (vertices.len() - 1) as u32
            });
        }
        triangles.push(corner);
    }
    let out = Rc::new(LimitMesh { mesh: SelectedMesh { vertices, triangles }, normals, closed: false });
    SMOOTH.with(|l| *l.borrow_mut() = Some((key, out.clone())));
    out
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
    /// Another object's triangles with smooth normals across each face of it and sharp ones
    /// at its edges ([`smooth_mesh`]): stones on a curved face of a solid follow the face, not
    /// the facet under them.
    Smooth(Rc<LimitMesh>),
}

impl<'a> PickedSurface<'a> {
    /// The surface of a selected object: a cage's limit surface, or the object's triangles.
    pub fn of(s: &'a Selected) -> Option<PickedSurface<'a>> {
        if let Some(g) = &s.exact
            && let Some(m) = cage_limit(g)
        {
            return Some(Self::Limit(m));
        }
        s.mesh.as_ref().filter(|m| !m.triangles.is_empty()).map(|m| Self::Smooth(smooth_mesh(m)))
    }

    pub fn mesh(&self) -> &SelectedMesh {
        match self {
            Self::Mesh(m, _) => m,
            Self::Limit(l) | Self::Smooth(l) => &l.mesh,
        }
    }

    /// Unit normals at the vertices, for a smooth surface.
    pub fn normals(&self) -> Option<&[Vec3]> {
        match self {
            Self::Mesh(m, n) => n.filter(|n| n.len() == m.vertices.len()),
            Self::Limit(l) | Self::Smooth(l) => Some(&l.normals),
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

    /// Where the line of sight `origin + t·direction` (t > 0) first meets the surface, and the
    /// unit normal there facing back along the line (toward the viewer); on a smooth surface
    /// the normal is blended from the vertex normals.
    pub fn ray_hit(&self, origin: Vec3, direction: Vec3) -> Option<(Vec3, Vec3)> {
        let m = self.mesh();
        let mut best: Option<(f64, [u32; 3], f64, f64, Vec3)> = None;
        for t in &m.triangles {
            let [a, b, c] = t.map(|i| m.vertices[i as usize]);
            if let Some((h, n, u, v)) = crate::path::ray_triangle_uv(origin, direction, a, b, c)
                && h > 1e-9
                && best.as_ref().is_none_or(|x| h < x.0)
            {
                best = Some((h, *t, u, v, n));
            }
        }
        let (h, t, u, v, facet) = best?;
        let facet = if dot(facet, direction) > 0.0 { scale(facet, -1.0) } else { facet };
        let n = match self.normals() {
            Some(ns) => blended_normal(ns, t, u, v, facet),
            None => facet,
        };
        Some((add(origin, scale(direction, h)), n))
    }

    /// Where a point event lands on this surface in any view: where the line of sight OM9 sent
    /// with the event first meets the surface. None without a line of sight, or when it misses.
    ///
    /// A point snapped to something hidden behind the surface (an edge at the object's back)
    /// does not pull the spot off the cursor: then, and when the line through the point misses,
    /// the line of sight through the cursor itself counts, when OM9 sent it.
    pub fn view_hit(&self, e: &om9_addon_abi::session::Event) -> Option<(Vec3, Vec3)> {
        let (o, d) = e.view_ray()?;
        let hit = self.ray_hit(o, d);
        let point = match &e.input {
            om9_addon_abi::session::Input::Point { point } | om9_addon_abi::session::Input::Hover { point } => Some(*point),
            _ => None,
        };
        let hidden = |h: &(Vec3, Vec3)| point.is_some_and(|p| dot(sub(p, h.0), d) > 1e-3);
        match (hit, e.cursor_ray()) {
            (Some(h), Some((co, cd))) if hidden(&h) => self.ray_hit(co, cd).or(Some(h)),
            (None, Some((co, cd))) => self.ray_hit(co, cd),
            (hit, _) => hit,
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

// ---- Picking a cage's parts as the user sees them ------------------------------------------

/// The smooth surface of a cage as triangles that know their cage face, for picking.
struct PickMesh {
    verts: Vec<Vec3>,
    tris: Vec<[u32; 3]>,
    face: Vec<u32>,
}

thread_local! {
    static PICK: RefCell<Option<(u64, Rc<PickMesh>)>> = const { RefCell::new(None) };
}

fn pick_mesh(p: &Poly, s: &Sharpness) -> Option<Rc<PickMesh>> {
    let n = p.verts.len() as u32;
    if p.faces.is_empty() || p.faces.iter().any(|f| f.len() < 3 || f.iter().any(|i| *i >= n)) {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for v in &p.verts {
        v.map(f64::to_bits).hash(&mut h);
    }
    p.faces.hash(&mut h);
    for (e, k) in &s.edges {
        (e, k.to_bits()).hash(&mut h);
    }
    for (v, k) in &s.verts {
        (v, k.to_bits()).hash(&mut h);
    }
    let key = h.finish();
    if let Some(m) = PICK.with(|l| l.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, m)| m.clone())) {
        return Some(m);
    }
    // Refining keeps the children of a face together: face f's n sides become n quads in a
    // row at the first step, and each quad becomes 4 in a row at every later one.
    let levels = levels_for(p.faces.len()).clamp(1, 3);
    let (fine, fs) = sharp::refine(&p.oriented(), levels, s);
    let verts = limit_points(&fine, &fs);
    let mut first = Vec::with_capacity(p.faces.len() + 1);
    let mut at = 0usize;
    for f in &p.faces {
        first.push(at);
        at += f.len();
    }
    first.push(at);
    let per = 1usize << (2 * (levels - 1));
    let (mut tris, mut face) = (Vec::new(), Vec::new());
    for (q, f) in fine.faces.iter().enumerate() {
        let top = q / per;
        let owner = first.partition_point(|&k| k <= top).saturating_sub(1) as u32;
        for i in 1..f.len().saturating_sub(1) {
            tris.push([f[0], f[i], f[i + 1]]);
            face.push(owner);
        }
    }
    let m = Rc::new(PickMesh { verts, tris, face });
    PICK.with(|l| *l.borrow_mut() = Some((key, m.clone())));
    Some(m)
}

/// Where the line of sight `origin + t direction` (t > 0) first meets the smooth surface of
/// cage `p` (creases `s`): the cage face whose part of the surface it meets, and the point.
pub fn sight_hit(p: &Poly, s: &Sharpness, origin: Vec3, direction: Vec3) -> Option<(usize, Vec3)> {
    let m = pick_mesh(p, s)?;
    let d = unit(direction);
    let mut best: Option<(f64, usize)> = None;
    for (i, t) in m.tris.iter().enumerate() {
        let [a, b, c] = t.map(|k| m.verts[k as usize]);
        if let Some((h, ..)) = crate::path::ray_triangle_uv(origin, d, a, b, c)
            && h > 1e-9
            && best.is_none_or(|(bh, _)| h < bh)
        {
            best = Some((h, i));
        }
    }
    best.map(|(h, i)| (m.face[i] as usize, add(origin, scale(d, h))))
}

/// How far the line through `o` along unit `d` passes from segment `a`-`b`, and how far along
/// the line that closest spot is.
fn line_segment_gap(o: Vec3, d: Vec3, a: Vec3, b: Vec3) -> (f64, f64) {
    let u = sub(b, a);
    let w = sub(a, o);
    let (uu, ud) = (dot(u, u), dot(u, d));
    let den = uu - ud * ud;
    let mut t = if den > 1e-18 { ((ud * dot(w, d)) - dot(w, u)) / den } else { 0.0 };
    t = t.clamp(0.0, 1.0);
    let q = add(a, scale(u, t));
    let along = dot(sub(q, o), d);
    let gap = norm(sub(sub(q, o), scale(d, along)));
    (gap, along)
}

/// The faces around face `f` (it and those sharing a point with it).
fn around(p: &Poly, f: usize) -> Vec<usize> {
    let own: std::collections::BTreeSet<u32> = p.faces[f].iter().copied().collect();
    (0..p.faces.len()).filter(|&g| p.faces[g].iter().any(|v| own.contains(v))).collect()
}

/// How a click picks part of a cage: along the line of sight it came with (any view), else
/// along `normal` (the CPlane normal) through the point, nearest the viewer.
#[derive(Debug, Clone, Copy)]
pub struct Aim {
    pub point: Vec3,
    pub sight: Option<(Vec3, Vec3)>,
    pub normal: Vec3,
}

impl Aim {
    /// The k-th clicked point of a flow, else (with no k-th point yet) the point the cursor is
    /// over now.
    pub fn of(e: &om9_addon_abi::session::Event, c: &crate::cmd::Collected, k: usize, hover: Option<Vec3>) -> Option<Aim> {
        let normal = e.plane.normal();
        if let Some(point) = c.p(k) {
            return Some(Aim { point, sight: c.sight(k), normal });
        }
        hover.map(|point| Aim { point, sight: e.view_ray(), normal })
    }

    /// The point of a click or move event.
    pub fn event(e: &om9_addon_abi::session::Event, point: Vec3) -> Aim {
        Aim { point, sight: e.view_ray(), normal: e.plane.normal() }
    }

    /// The cage face under the cursor: where the line of sight meets the smooth surface, else
    /// the face whose middle is nearest the line.
    pub fn face(&self, p: &Poly, s: &Sharpness) -> Option<usize> {
        match self.sight {
            Some((o, d)) => sight_hit(p, s, o, d).map(|(f, _)| f).or_else(|| p.pick_face(self.point, scale(d, -1.0))),
            None => p.pick_face(self.point, self.normal),
        }
    }

    /// The cage edge under the cursor: of the edges around the face under it, the one the line
    /// of sight passes nearest (without a hit, of all edges; ties go to the nearer one).
    pub fn edge(&self, p: &Poly, s: &Sharpness) -> Option<Edge> {
        let Some((o, d)) = self.sight else { return p.pick_edge(self.point, self.normal) };
        let edges: Vec<Edge> = match sight_hit(p, s, o, d) {
            Some((f, _)) => {
                let mut v: Vec<Edge> = around(p, f)
                    .into_iter()
                    .flat_map(|g| {
                        let face = &p.faces[g];
                        (0..face.len()).map(move |k| super::edge(face[k], face[(k + 1) % face.len()]))
                    })
                    .collect();
                v.sort_unstable();
                v.dedup();
                v
            }
            None => p.edge_faces().keys().copied().collect(),
        };
        let gap = |e: Edge| line_segment_gap(o, d, p.verts[e.0 as usize], p.verts[e.1 as usize]);
        let best = edges.iter().map(|&e| gap(e).0).fold(f64::MAX, f64::min);
        edges
            .into_iter()
            .filter(|&e| gap(e).0 <= best + 1e-6 * (1.0 + best))
            .min_by(|&a, &b| gap(a).1.total_cmp(&gap(b).1))
    }

    /// The cage point under the cursor: of the points around the face under it, the one
    /// nearest the line of sight (without a hit, of all points; ties go to the nearer one).
    pub fn vertex(&self, p: &Poly, s: &Sharpness) -> Option<u32> {
        let (o, d, near) = match self.sight {
            Some((o, d)) => (o, d, sight_hit(p, s, o, d).map(|(f, _)| p.face_verts(&around(p, f).into_iter().collect()))),
            None => (self.point, unit(scale(self.normal, -1.0)), None),
        };
        let used = near.unwrap_or_else(|| p.face_verts(&(0..p.faces.len()).collect()));
        let gap = |v: u32| {
            let c = sub(p.verts[v as usize], o);
            (norm(sub(c, scale(d, dot(c, d)))), dot(c, d))
        };
        let best = used.iter().map(|&v| gap(v).0).fold(f64::MAX, f64::min);
        used.into_iter()
            .filter(|&v| gap(v).0 <= best + 1e-6 * (1.0 + best))
            .min_by(|&a, &b| gap(a).1.total_cmp(&gap(b).1))
    }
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
    fn limit_mesh_within_keeps_the_tolerance_with_few_triangles_and_stays_closed() {
        // A pointed block: tight corners, flat sides, and a torus, bent all over.
        let mut block = box_cage([-5.0, -5.0, -5.0], [5.0, 5.0, 5.0], [3, 3, 3]);
        for v in &mut block.verts {
            v[2] *= 1.0 + 0.05 * v[0];
        }
        for (name, p) in [("torus", torus(16, 8, 10.0, 1.5)), ("block", block)] {
            let s = Sharpness::default();
            let deep = limit_mesh(&p, &s, 5).mesh;
            let volume = |m: &SelectedMesh| m.volume();
            for tol in [0.05, 0.01] {
                let m = limit_mesh_within(&p, &s, tol, 3.0, 1 << 18);
                let poly = Poly { verts: m.vertices.clone(), faces: m.triangles.iter().map(|t| t.to_vec()).collect() };
                assert!(poly.is_closed(), "{name} {tol}: a gap between a coarse and a fine quad");
                assert!(volume(&m) > 0.0 && (volume(&m) / volume(&deep) - 1.0).abs() < 0.02, "{name} {tol}");
                assert!(m.triangles.len() < deep.triangles.len() / 4, "{name} {tol}: {} triangles", m.triangles.len());
                let worst = m.triangles.iter().step_by(m.triangles.len() / 60 + 1).map(|t| {
                    let [a, b, c] = t.map(|i| m.vertices[i as usize]);
                    let q = scale(add(add(a, b), c), 1.0 / 3.0);
                    deep.triangles.iter().map(|d| {
                        let [a, b, c] = d.map(|i| deep.vertices[i as usize]);
                        norm(sub(q, crate::sdf::closest_on_triangle(q, a, b, c)))
                    }).fold(f64::INFINITY, f64::min)
                }).fold(0.0, f64::max);
                assert!(worst <= tol * 1.05, "{name} {tol}: facet {worst} off the surface");
            }
            // The angle alone refines too, and the cap ends it.
            let count = |angle| limit_mesh_within(&p, &s, 0.3, angle, 1 << 18).triangles.len();
            assert!(count(0.1) > count(0.4), "{name}");
        }
        assert!(limit_mesh_within(&torus(16, 8, 10.0, 1.5), &Sharpness::default(), 1e-9, 0.001, 10_000).triangles.len() <= 20_000);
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

    #[test]
    fn aim_picks_the_face_edge_and_point_under_the_cursor_from_an_oblique_view() {
        // An 8 mm box cage, 2 x 2 x 2 faces, seen from the default Perspective eye.
        let p = box_cage([-4.0, -4.0, 0.0], [4.0, 4.0, 8.0], [2, 2, 2]);
        let s = Sharpness::default();
        let eye = [35.0, -35.0, 35.0];
        let aim = |at: Vec3| Aim { point: at, sight: Some((eye, unit(sub(at, eye)))), normal: [0.0, 0.0, 1.0] };
        let limit = limit_mesh(&p, &s, 3);
        let on = PickedSurface::Limit(Rc::new(limit));
        // Front face near the top: the front face's upper right quarter (the old pick along
        // the CPlane normal took the left side).
        let spot = on.closest([2.0, -5.0, 6.5], None).unwrap().0;
        let f = aim(spot).face(&p, &s).unwrap();
        let c = p.face_center(f);
        assert!((c[1] + 4.0).abs() < 1e-9 && c[0] > 0.0 && c[2] > 4.0, "face {f} at {c:?}");
        // The cage edge in the middle of the front face's top half, and the top front corner.
        let ed = aim([0.0, -4.0, 6.0]).edge(&p, &s).unwrap();
        let ends = [p.verts[ed.0 as usize], p.verts[ed.1 as usize]];
        assert!(ends.iter().all(|q| q[0].abs() < 1e-9 && (q[1] + 4.0).abs() < 1e-9 && q[2] >= 4.0 - 1e-9), "{ends:?}");
        let v = aim([4.0, -4.0, 8.0]).vertex(&p, &s).unwrap();
        assert_eq!(p.verts[v as usize], [4.0, -4.0, 8.0]);
        // The hidden back corner is never taken over the visible one in front of it.
        let back = [-4.0, 4.0, 0.0];
        let v = aim(back).vertex(&p, &s).unwrap();
        assert_ne!(p.verts[v as usize], back);
        // Without a line of sight: along the CPlane normal, the highest, as before.
        let top = Aim { point: [2.0, -2.0, 0.0], sight: None, normal: [0.0, 0.0, 1.0] }.face(&p, &s).unwrap();
        assert!((p.face_center(top)[2] - 8.0).abs() < 1e-9);
    }

    #[test]
    fn smooth_mesh_keeps_a_box_sharp_and_a_cylinder_round() {
        // A box: every corner normal is its own face's.
        let p = box_cage([0.0, 0.0, 0.0], [2.0, 2.0, 2.0], [1, 1, 1]);
        let mut tris = Vec::new();
        for f in &p.faces {
            tris.push([f[0], f[1], f[2]]);
            tris.push([f[0], f[2], f[3]]);
        }
        let b = smooth_mesh(&SelectedMesh { vertices: p.verts.clone(), triangles: tris });
        for t in &b.mesh.triangles {
            let [x, y, z] = t.map(|i| b.mesh.vertices[i as usize]);
            let f = unit(cross(sub(y, x), sub(z, x)));
            for &i in t {
                assert!(dot(b.normals[i as usize], f) > 1.0 - 1e-12);
            }
        }
        // A 24-sided cylinder side: the normals point straight out from the axis.
        let n = 24;
        let mut vertices = Vec::new();
        for k in 0..n {
            let a = k as f64 / n as f64 * std::f64::consts::TAU;
            vertices.push([a.cos(), a.sin(), 0.0]);
            vertices.push([a.cos(), a.sin(), 1.0]);
        }
        let mut triangles = Vec::new();
        for k in 0..n as u32 {
            let (a, b, c, d) = (2 * k, 2 * k + 1, 2 * ((k + 1) % n as u32), 2 * ((k + 1) % n as u32) + 1);
            triangles.push([a, c, d]);
            triangles.push([a, d, b]);
        }
        let s = smooth_mesh(&SelectedMesh { vertices, triangles });
        for (p, nn) in s.mesh.vertices.iter().zip(&s.normals) {
            let radial = unit([p[0], p[1], 0.0]);
            assert!(dot(*nn, radial) > 1.0 - 1e-9, "{p:?} {nn:?}");
        }
    }
}
