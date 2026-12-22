// SPDX-License-Identifier: LGPL-2.1-or-later
//! Volume of the union of several closed meshes by parallel ray casting, without any Boolean.
//!
//! Rays run along +Z through the centre of every cell of an XY grid. On each ray, every part
//! contributes the Z intervals where it is inside (winding from the outward normals); the
//! intervals of all parts are merged, so faces or edges that coincide between parts never need
//! to be resolved the way a Boolean must. The union length times the cell area integrates the
//! union volume. Each merged piece is shared equally between the parts that cover it, so the
//! per-part shares always add up to the union and give the "% of weight" of each part.
//!
//! Along Z the integration is exact for the mesh; across XY the midpoint rule converges with
//! the square of the spacing. [`ray_union`] is the independent check for the OCCT fused volume
//! and the fallback when the fuse fails.
use crate::{Error, Result};

/// One closed, outward-oriented triangle mesh in world millimetres.
#[derive(Debug, Clone, Copy)]
pub struct PartMesh<'a> {
    pub points: &'a [[f64; 3]],
    pub triangles: &'a [[u32; 3]],
}

#[derive(Debug, Clone, PartialEq)]
pub struct RayUnion {
    /// Union volume (mm³).
    pub union_mm3: f64,
    /// Union volume shared out per part (sums to `union_mm3`).
    pub share_mm3: Vec<f64>,
    /// Each part's own volume, overlaps included (mm³).
    pub part_mm3: Vec<f64>,
    pub spacing_mm: f64,
    pub rays: usize,
    /// Metal removed by cutter parts (stone seats), when any were given (mm³).
    pub removed_mm3: f64,
    /// Parts before this index are metal; the rest are cutters.
    pub metal_parts: usize,
}

impl RayUnion {
    /// Volume counted twice or more when parts are simply added (mm³).
    pub fn overlap_mm3(&self) -> f64 {
        (self.part_mm3.iter().take(self.metal_parts).sum::<f64>() - self.union_mm3 - self.removed_mm3).max(0.0)
    }
}

/// Pick a spacing that keeps the ray count near `target_rays` for this extent, but never
/// coarser than `max_spacing_mm`.
pub fn spacing_for(parts: &[PartMesh<'_>], target_rays: usize, max_spacing_mm: f64) -> f64 {
    let Some((lo, hi)) = bounds(parts) else { return max_spacing_mm };
    let area = ((hi[0] - lo[0]) * (hi[1] - lo[1])).max(1e-9);
    (area / target_rays.max(1) as f64).sqrt().min(max_spacing_mm).max(1e-4)
}

/// Axis-aligned bounds of the parts' referenced points.
pub fn bounds(parts: &[PartMesh<'_>]) -> Option<([f64; 3], [f64; 3])> {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for part in parts {
        for t in part.triangles {
            for &v in t {
                let p = part.points.get(v as usize)?;
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
    }
    lo[0].is_finite().then_some((lo, hi))
}

/// Ray-cast union volume of `parts` with grid `spacing_mm`.
pub fn ray_union(parts: &[PartMesh<'_>], spacing_mm: f64) -> Result<RayUnion> {
    ray_union_minus(parts, parts.len(), spacing_mm)
}

/// Like [`ray_union`], but parts from index `cutters_from` on are cutters (stone seats): metal
/// inside any cutter is not counted, and the amount is reported as `removed_mm3`. Cutters get no
/// share.
pub fn ray_union_minus(parts: &[PartMesh<'_>], cutters_from: usize, spacing_mm: f64) -> Result<RayUnion> {
    ray_union_window(parts, cutters_from, spacing_mm, None)
}

/// [`ray_union_minus`] with rays only inside the XY `window` (min, max). Volumes are those of
/// the part of the body above the window: used to measure what cutters remove without casting
/// rays where nothing is cut.
pub fn ray_union_window(parts: &[PartMesh<'_>], cutters_from: usize, spacing_mm: f64,
    window: Option<([f64; 2], [f64; 2])>) -> Result<RayUnion> {
    if parts.is_empty() { return Err(Error::Missing("metal union parts")); }
    if !(spacing_mm.is_finite() && spacing_mm > 0.0) { return Err(Error::Invalid("metal union spacing")); }
    for part in parts {
        if part.triangles.is_empty() { return Err(Error::Invalid("metal union empty part")); }
        if part.triangles.iter().flatten().any(|&v| v as usize >= part.points.len()) {
            return Err(Error::Invalid("metal union triangle index"));
        }
        if part.points.iter().flatten().any(|c| !c.is_finite()) {
            return Err(Error::Invalid("metal union point"));
        }
    }
    let (mut lo, mut hi) = bounds(parts).ok_or(Error::Invalid("metal union bounds"))?;
    if let Some((wlo, whi)) = window {
        for k in 0..2 { lo[k] = lo[k].max(wlo[k]); hi[k] = hi[k].min(whi[k]); }
        if lo[0] >= hi[0] || lo[1] >= hi[1] {
            let n = parts.len();
            return Ok(RayUnion { union_mm3: 0.0, share_mm3: vec![0.0; n], part_mm3: vec![0.0; n], spacing_mm, rays: 0,
                removed_mm3: 0.0, metal_parts: cutters_from.min(n) });
        }
    }
    let h = spacing_mm;
    let nx = (((hi[0] - lo[0]) / h).ceil() as usize).max(1);
    let ny = (((hi[1] - lo[1]) / h).ceil() as usize).max(1);
    if nx.saturating_mul(ny) > 64_000_000 { return Err(Error::Budget("metal union rays")); }
    // A tiny irrational offset keeps rays off mesh vertices and edges laid on the grid.
    let jitter = [h * 0.000_137_2, h * 0.000_271_9];
    let ox = lo[0] + 0.5 * h + jitter[0];
    let oy = lo[1] + 0.5 * h + jitter[1];

    // Bin (part, triangle) into grid rows: each row lists the triangles whose Y range meets it.
    let mut rows: Vec<Vec<(u32, u32)>> = vec![Vec::new(); ny];
    for (pi, part) in parts.iter().enumerate() {
        for (ti, t) in part.triangles.iter().enumerate() {
            let ys = t.map(|v| part.points[v as usize][1]);
            let y0 = ys.iter().cloned().fold(f64::INFINITY, f64::min);
            let y1 = ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            let j0 = (((y0 - oy) / h).ceil().max(0.0)) as usize;
            let j1 = (((y1 - oy) / h).floor()).min(ny as f64 - 1.0);
            if j1 < 0.0 { continue; }
            for row in rows.iter_mut().take(j1 as usize + 1).skip(j0) {
                row.push((pi as u32, ti as u32));
            }
        }
    }

    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 16);
    let chunk = ny.div_ceil(threads);
    let n_parts = parts.len();
    let results: Vec<(f64, Vec<f64>, Vec<f64>, f64)> = std::thread::scope(|scope| {
        let handles: Vec<_> = rows
            .chunks(chunk.max(1))
            .enumerate()
            .map(|(c, chunk_rows)| {
                scope.spawn(move || {
                    let mut union = 0.0;
                    let mut removed = 0.0;
                    let mut share = vec![0.0; n_parts];
                    let mut own = vec![0.0; n_parts];
                    let mut hits: Vec<Vec<(f64, i32)>> = vec![Vec::new(); n_parts];
                    let mut events: Vec<(f64, i32, u32)> = Vec::new();
                    // Triangles of one row, re-binned per column range for this row.
                    for (r, row) in chunk_rows.iter().enumerate() {
                        let j = c * chunk + r;
                        let y = oy + j as f64 * h;
                        // Column bins for this row.
                        let mut cols: Vec<Vec<(u32, u32)>> = vec![Vec::new(); nx];
                        for &(pi, ti) in row {
                            let part = &parts[pi as usize];
                            let t = part.triangles[ti as usize];
                            let xs = t.map(|v| part.points[v as usize][0]);
                            let x0 = xs.iter().cloned().fold(f64::INFINITY, f64::min);
                            let x1 = xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                            let i0 = (((x0 - ox) / h).ceil().max(0.0)) as usize;
                            let i1 = ((x1 - ox) / h).floor().min(nx as f64 - 1.0);
                            if i1 < 0.0 { continue; }
                            for col in cols.iter_mut().take(i1 as usize + 1).skip(i0) {
                                col.push((pi, ti));
                            }
                        }
                        for (i, col) in cols.iter().enumerate() {
                            if col.is_empty() { continue; }
                            let x = ox + i as f64 * h;
                            for list in hits.iter_mut() { list.clear(); }
                            for &(pi, ti) in col {
                                let part = &parts[pi as usize];
                                let [a, b, cc] = part.triangles[ti as usize].map(|v| part.points[v as usize]);
                                if let Some((z, entering)) = ray_hit(x, y, a, b, cc) {
                                    hits[pi as usize].push((z, if entering { 1 } else { -1 }));
                                }
                            }
                            events.clear();
                            for (pi, list) in hits.iter_mut().enumerate() {
                                if list.len() < 2 { continue; }
                                list.sort_by(|p, q| p.0.total_cmp(&q.0));
                                // Winding: inside while the running count is positive.
                                let mut winding = 0;
                                let mut start = 0.0;
                                for &(z, s) in list.iter() {
                                    let before = winding;
                                    winding += s;
                                    if before <= 0 && winding > 0 { start = z; }
                                    if before > 0 && winding <= 0 {
                                        own[pi] += z - start;
                                        events.push((start, 1, pi as u32));
                                        events.push((z, -1, pi as u32));
                                    }
                                }
                            }
                            if events.is_empty() { continue; }
                            events.sort_by(|p, q| p.0.total_cmp(&q.0).then(q.1.cmp(&p.1)));
                            let mut covering: Vec<u32> = Vec::new();
                            let mut cutting = 0i32;
                            let mut last = events[0].0;
                            for &(z, kind, pi) in events.iter() {
                                let len = z - last;
                                if len > 0.0 && !covering.is_empty() {
                                    if cutting > 0 {
                                        removed += len;
                                    } else {
                                        union += len;
                                        let part_len = len / covering.len() as f64;
                                        for &p in &covering { share[p as usize] += part_len; }
                                    }
                                }
                                last = z;
                                if pi as usize >= cutters_from { cutting += kind; }
                                else if kind > 0 { covering.push(pi); }
                                else if let Some(at) = covering.iter().position(|&p| p == pi) { covering.swap_remove(at); }
                            }
                        }
                    }
                    (union, share, own, removed)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("metal union worker")).collect()
    });
    let area = h * h;
    let mut union = 0.0;
    let mut removed = 0.0;
    let mut share = vec![0.0; n_parts];
    let mut own = vec![0.0; n_parts];
    for (u, s, o, r) in results {
        union += u;
        removed += r;
        for k in 0..n_parts { share[k] += s[k]; own[k] += o[k]; }
    }
    let scale = |v: f64| v * area;
    let result = RayUnion {
        union_mm3: scale(union),
        share_mm3: share.into_iter().map(scale).collect(),
        part_mm3: own.into_iter().map(scale).collect(),
        spacing_mm: h,
        rays: nx * ny,
        removed_mm3: scale(removed),
        metal_parts: cutters_from.min(n_parts),
    };
    if !result.union_mm3.is_finite() || (window.is_none() && result.union_mm3 <= 0.0) {
        return Err(Error::Invalid("metal union volume"));
    }
    Ok(result)
}

/// Where the vertical line through (x, y) meets triangle abc: its Z and whether the ray enters
/// the solid there (outward normal pointing down).
fn ray_hit(x: f64, y: f64, a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<(f64, bool)> {
    let d = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
    if d.abs() < 1e-300 { return None; }
    let w0 = ((b[0] - x) * (c[1] - y) - (c[0] - x) * (b[1] - y)) / d;
    let w1 = ((c[0] - x) * (a[1] - y) - (a[0] - x) * (c[1] - y)) / d;
    let w2 = 1.0 - w0 - w1;
    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 { return None; }
    let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
    Some((z, d < 0.0))
}

/// Wall thickness along the outward normal at `point`: distance to the next surface hit when
/// marching inward through `mesh`. `None` when the inward ray leaves without a hit.
pub fn inward_thickness(mesh: PartMesh<'_>, point: [f64; 3], normal: [f64; 3]) -> Option<f64> {
    let len = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
    if !(len > 0.0) { return None; }
    let dir = [-normal[0] / len, -normal[1] / len, -normal[2] / len];
    let origin = [point[0] + dir[0] * 1e-6, point[1] + dir[1] * 1e-6, point[2] + dir[2] * 1e-6];
    let mut best: Option<f64> = None;
    for t in mesh.triangles {
        let [a, b, c] = t.map(|v| mesh.points[v as usize]);
        if let Some(s) = ray_triangle(origin, dir, a, b, c)
            && s > 1e-6
            && best.is_none_or(|b| s < b)
        {
            best = Some(s);
        }
    }
    best
}

/// Möller–Trumbore ray/triangle distance.
fn ray_triangle(o: [f64; 3], d: [f64; 3], a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<f64> {
    let sub = |p: [f64; 3], q: [f64; 3]| [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
    let cross = |p: [f64; 3], q: [f64; 3]| [p[1] * q[2] - p[2] * q[1], p[2] * q[0] - p[0] * q[2], p[0] * q[1] - p[1] * q[0]];
    let dot = |p: [f64; 3], q: [f64; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
    let e1 = sub(b, a);
    let e2 = sub(c, a);
    let p = cross(d, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-14 { return None; }
    let inv = 1.0 / det;
    let s = sub(o, a);
    let u = dot(s, p) * inv;
    if !(0.0..=1.0).contains(&u) { return None; }
    let q = cross(s, e1);
    let v = dot(d, q) * inv;
    if v < 0.0 || u + v > 1.0 { return None; }
    Some(dot(e2, q) * inv)
}


/// A hit on the welded body under the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyHit {
    pub part: usize,
    pub distance: f64,
    pub point: [f64; 3],
    /// Outward unit normal of the triangle hit.
    pub normal: [f64; 3],
}

#[derive(Debug, Clone, Copy)]
struct BvhNode {
    min: [f64; 3],
    max: [f64; 3],
    /// Leaf: first triangle and count. Inner: left child index, count 0 (right = left + 1).
    first: u32,
    count: u32,
}

/// A bounding-volume hierarchy over every part's triangles, built once per measurement, so the
/// pointer can ask "which part, how thick here" every frame without slowing the viewport.
#[derive(Debug, Clone, Default)]
pub struct BodyIndex {
    triangles: Vec<(u32, [[f64; 3]; 3])>,
    nodes: Vec<BvhNode>,
}

const LEAF_TRIANGLES: usize = 6;

impl BodyIndex {
    pub fn build(parts: &[PartMesh<'_>]) -> Self {
        let mut triangles = Vec::new();
        for (part, mesh) in parts.iter().enumerate() {
            for t in mesh.triangles {
                let p = |i: u32| mesh.points.get(i as usize).copied();
                if let (Some(a), Some(b), Some(c)) = (p(t[0]), p(t[1]), p(t[2])) { triangles.push((part as u32, [a, b, c])); }
            }
        }
        let mut index = Self { triangles, nodes: Vec::new() };
        if !index.triangles.is_empty() {
            index.nodes.push(BvhNode { min: [0.0; 3], max: [0.0; 3], first: 0, count: 0 });
            let n = index.triangles.len();
            index.split(0, 0, n);
        }
        index
    }

    pub fn is_empty(&self) -> bool { self.triangles.is_empty() }

    fn split(&mut self, node: usize, start: usize, end: usize) {
        let (mut min, mut max) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        let (mut cmin, mut cmax) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for (_, tri) in &self.triangles[start..end] {
            for p in tri { for k in 0..3 { min[k] = min[k].min(p[k]); max[k] = max[k].max(p[k]); } }
            let c = centroid(tri);
            for k in 0..3 { cmin[k] = cmin[k].min(c[k]); cmax[k] = cmax[k].max(c[k]); }
        }
        self.nodes[node].min = min;
        self.nodes[node].max = max;
        if end - start <= LEAF_TRIANGLES {
            self.nodes[node].first = start as u32;
            self.nodes[node].count = (end - start) as u32;
            return;
        }
        let axis = (0..3).max_by(|&a, &b| (cmax[a] - cmin[a]).total_cmp(&(cmax[b] - cmin[b]))).unwrap_or(0);
        let mid = start + (end - start) / 2;
        self.triangles[start..end].select_nth_unstable_by(mid - start, |a, b| centroid(&a.1)[axis].total_cmp(&centroid(&b.1)[axis]));
        let left = self.nodes.len();
        self.nodes.push(BvhNode { min: [0.0; 3], max: [0.0; 3], first: 0, count: 0 });
        self.nodes.push(BvhNode { min: [0.0; 3], max: [0.0; 3], first: 0, count: 0 });
        self.nodes[node].first = left as u32;
        self.nodes[node].count = 0;
        self.split(left, start, mid);
        self.split(left + 1, mid, end);
    }

    /// Every crossing of the ray with a part boundary at `t > t_min`: (t, part, triangle).
    fn crossings(&self, o: [f64; 3], d: [f64; 3], t_min: f64, nearest_only: bool) -> Vec<(f64, u32, usize)> {
        let mut out: Vec<(f64, u32, usize)> = Vec::new();
        if self.nodes.is_empty() { return out; }
        let inv = d.map(|v| if v.abs() > 1e-300 { 1.0 / v } else { f64::INFINITY.copysign(v) });
        let mut stack = vec![0usize];
        while let Some(i) = stack.pop() {
            let node = self.nodes[i];
            let best = if nearest_only { out.first().map_or(f64::INFINITY, |h| h.0) } else { f64::INFINITY };
            if !slab(o, inv, node.min, node.max, t_min, best) { continue; }
            if node.count == 0 {
                stack.push(node.first as usize);
                stack.push(node.first as usize + 1);
                continue;
            }
            for k in node.first as usize..(node.first + node.count) as usize {
                let (part, [a, b, c]) = self.triangles[k];
                if let Some(t) = ray_triangle(o, d, a, b, c) && t > t_min {
                    if nearest_only {
                        if out.first().is_none_or(|h| t < h.0) { out.clear(); out.push((t, part, k)); }
                    } else {
                        out.push((t, part, k));
                    }
                }
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// The first part boundary the ray meets.
    pub fn raycast(&self, origin: [f64; 3], direction: [f64; 3]) -> Option<BodyHit> {
        let d = normalize(direction)?;
        let (t, part, k) = *self.crossings(origin, d, 0.0, true).first()?;
        let normal = normalize(face_normal(&self.triangles[k].1))?;
        Some(BodyHit { part: part as usize, distance: t, point: add_scaled(origin, d, t), normal })
    }

    /// Wall thickness of the welded body at a surface point: walk inward along −normal and stop
    /// where the ray has left every overlapping part (inner faces of overlaps are skipped).
    pub fn thickness(&self, point: [f64; 3], normal: [f64; 3]) -> Option<f64> {
        let n = normalize(normal)?;
        let d = [-n[0], -n[1], -n[2]];
        let eps = 1e-6;
        let start = add_scaled(point, n, eps);
        let hits = self.crossings(start, d, 0.0, false);
        let mut depth = 0i32;
        let mut last = None;
        for (t, _, k) in hits {
            let entering = dot3(face_normal(&self.triangles[k].1), d) < 0.0;
            depth += if entering { 1 } else { -1 };
            if depth <= 0 && last.is_some() { return Some(t - eps); }
            last = Some(t);
        }
        None
    }
}

fn centroid(t: &[[f64; 3]; 3]) -> [f64; 3] {
    [(t[0][0] + t[1][0] + t[2][0]) / 3.0, (t[0][1] + t[1][1] + t[2][1]) / 3.0, (t[0][2] + t[1][2] + t[2][2]) / 3.0]
}

fn face_normal(t: &[[f64; 3]; 3]) -> [f64; 3] {
    let u = [t[1][0] - t[0][0], t[1][1] - t[0][1], t[1][2] - t[0][2]];
    let v = [t[2][0] - t[0][0], t[2][1] - t[0][1], t[2][2] - t[0][2]];
    [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }

fn normalize(v: [f64; 3]) -> Option<[f64; 3]> {
    let l = dot3(v, v).sqrt();
    (l.is_finite() && l > 1e-300).then(|| [v[0] / l, v[1] / l, v[2] / l])
}

fn add_scaled(o: [f64; 3], d: [f64; 3], t: f64) -> [f64; 3] { [o[0] + d[0] * t, o[1] + d[1] * t, o[2] + d[2] * t] }

fn slab(o: [f64; 3], inv: [f64; 3], min: [f64; 3], max: [f64; 3], t_min: f64, t_max: f64) -> bool {
    let (mut lo, mut hi) = (t_min - 1e-9, t_max);
    for k in 0..3 {
        let mut a = (min[k] - 1e-9 - o[k]) * inv[k];
        let mut b = (max[k] + 1e-9 - o[k]) * inv[k];
        if a.is_nan() || b.is_nan() { a = f64::NEG_INFINITY; b = f64::INFINITY; }
        if a > b { std::mem::swap(&mut a, &mut b); }
        lo = lo.max(a);
        hi = hi.min(b);
        if lo > hi { return false; }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(min: [f64; 3], size: [f64; 3]) -> (Vec<[f64; 3]>, Vec<[u32; 3]>) {
        let [x, y, z] = min;
        let [a, b, c] = size;
        let p = vec![
            [x, y, z], [x + a, y, z], [x + a, y + b, z], [x, y + b, z],
            [x, y, z + c], [x + a, y, z + c], [x + a, y + b, z + c], [x, y + b, z + c],
        ];
        // Outward-oriented faces.
        let t = vec![
            [0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4],
            [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7],
        ];
        (p, t)
    }

    #[test]
    fn one_cube_is_its_volume() {
        let (p, t) = cube([0.0; 3], [20.0, 20.0, 20.0]);
        let r = ray_union(&[PartMesh { points: &p, triangles: &t }], 0.1).unwrap();
        assert!((r.union_mm3 - 8000.0).abs() < 1e-6 * 8000.0, "{}", r.union_mm3);
    }

    #[test]
    fn half_overlapping_cubes_count_the_overlap_once() {
        let (p1, t1) = cube([0.0; 3], [4.0, 4.0, 4.0]);
        let (p2, t2) = cube([2.0, 0.0, 0.0], [4.0, 4.0, 4.0]);
        let parts = [PartMesh { points: &p1, triangles: &t1 }, PartMesh { points: &p2, triangles: &t2 }];
        let r = ray_union(&parts, 0.05).unwrap();
        assert!((r.union_mm3 - 96.0).abs() < 0.01, "{}", r.union_mm3);
        assert!((r.overlap_mm3() - 32.0).abs() < 0.01);
        assert!((r.share_mm3.iter().sum::<f64>() - r.union_mm3).abs() < 1e-9);
    }

    #[test]
    fn coincident_faces_and_edges_need_no_nudge() {
        // Two cubes sharing a whole face, plus a third sharing only an edge.
        let (p1, t1) = cube([0.0; 3], [2.0, 2.0, 2.0]);
        let (p2, t2) = cube([2.0, 0.0, 0.0], [2.0, 2.0, 2.0]);
        let (p3, t3) = cube([4.0, 2.0, 0.0], [2.0, 2.0, 2.0]);
        let parts = [
            PartMesh { points: &p1, triangles: &t1 },
            PartMesh { points: &p2, triangles: &t2 },
            PartMesh { points: &p3, triangles: &t3 },
        ];
        let r = ray_union(&parts, 0.05).unwrap();
        assert!((r.union_mm3 - 24.0).abs() < 0.01, "{}", r.union_mm3);
        assert!(r.overlap_mm3() < 0.01);
    }

    #[test]
    fn a_wall_reads_its_thickness() {
        let (p, t) = cube([0.0; 3], [10.0, 10.0, 1.5]);
        let mesh = PartMesh { points: &p, triangles: &t };
        let d = inward_thickness(mesh, [5.0, 5.0, 1.5], [0.0, 0.0, 1.0]).unwrap();
        assert!((d - 1.5).abs() < 1e-6);
    }

    #[test]
    fn the_index_finds_the_part_and_the_welded_wall_thickness() {
        // A 4 mm block with a 2 mm block overlapping its top half: 6 mm through the weld.
        let (p1, t1) = cube([0.0; 3], [4.0, 4.0, 4.0]);
        let (p2, t2) = cube([0.0, 0.0, 2.0], [4.0, 4.0, 4.0]);
        let index = BodyIndex::build(&[PartMesh { points: &p1, triangles: &t1 }, PartMesh { points: &p2, triangles: &t2 }]);
        let hit = index.raycast([1.0, 1.0, 50.0], [0.0, 0.0, -1.0]).unwrap();
        assert_eq!(hit.part, 1);
        assert!((hit.point[2] - 6.0).abs() < 1e-9);
        assert!((hit.normal[2] - 1.0).abs() < 1e-9);
        let thick = index.thickness(hit.point, hit.normal).unwrap();
        assert!((thick - 6.0).abs() < 1e-6, "{thick}");
        let side = index.raycast([-10.0, 1.0, 1.0], [1.0, 0.0, 0.0]).unwrap();
        assert_eq!(side.part, 0);
        assert!((index.thickness(side.point, side.normal).unwrap() - 4.0).abs() < 1e-6);
        assert!(index.raycast([10.0, 10.0, 50.0], [0.0, 0.0, -1.0]).is_none());
    }

    #[test]
    fn cutters_remove_the_seat_and_get_no_share() {
        let (p1, t1) = cube([0.0; 3], [4.0, 4.0, 4.0]);
        // A 2×2×2 seat cut into the top centre, sticking out above the metal.
        let (p2, t2) = cube([1.0, 1.0, 3.0], [2.0, 2.0, 2.0]);
        let parts = [PartMesh { points: &p1, triangles: &t1 }, PartMesh { points: &p2, triangles: &t2 }];
        let r = ray_union_minus(&parts, 1, 0.05).unwrap();
        assert!((r.union_mm3 - 60.0).abs() < 0.01, "{}", r.union_mm3);
        assert!((r.removed_mm3 - 4.0).abs() < 0.01, "{}", r.removed_mm3);
        assert_eq!(r.share_mm3[1], 0.0);
        assert!((r.share_mm3[0] - r.union_mm3).abs() < 1e-9);
    }
}
