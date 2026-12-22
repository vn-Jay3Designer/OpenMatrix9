// SPDX-License-Identifier: LGPL-2.1-or-later
//! Remove triangles without area from a mesh without opening it.
//!
//! A tessellator leaves triangles thinner than the numbers can tell apart: at a pole, along a seam, beside
//! a tiny edge. Dropping them opens holes, so each is removed the way a mesh editor does it:
//!
//! - its shortest edge has no length either: the edge is collapsed;
//! - it is flat along its longest edge: that edge is flipped with the triangle on the other side (on an
//!   open border the sliver is dropped, the border then runs through its third corner).
//!
//! No vertex moves farther than the grid step. A sliver that cannot be removed without changing the
//! topology is kept and counted.
use crate::{Error, Result};

/// What [`mend`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    /// Triangles removed because they had no area.
    pub removed: usize,
    /// Edges flipped to get rid of a flat triangle.
    pub flipped: usize,
    /// Slivers left in place: removing them would have changed the topology.
    pub kept: usize,
}

const DEAD: [u32; 3] = [u32::MAX; 3];

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn length(a: [f64; 3]) -> f64 { a[0].hypot(a[1]).hypot(a[2]) }

struct Shape {
    normal: [f64; 3],
    /// Height over the longest edge.
    height: f64,
    /// Grid size at this triangle.
    grid: f64,
    /// Corner index where the longest and the shortest edge start.
    longest: usize,
    shortest: usize,
    shortest_length: f64,
    longest_length: f64,
}

fn shape(points: &[[f64; 3]], triangle: [u32; 3], step: f64) -> Shape {
    let p = triangle.map(|i| points[i as usize]);
    let edges: [f64; 3] = std::array::from_fn(|i| length(sub(p[(i + 1) % 3], p[i])));
    let (mut longest, mut shortest) = (0, 0);
    for i in 1..3 {
        if edges[i] > edges[longest] { longest = i; }
        if edges[i] < edges[shortest] { shortest = i; }
    }
    let normal = cross(sub(p[1], p[0]), sub(p[2], p[0]));
    let reach = p.iter().flatten().fold(0.0_f64, |m, v| m.max(v.abs()));
    Shape {
        normal,
        height: if edges[longest] > 0.0 { length(normal) / edges[longest] } else { 0.0 },
        grid: reach * step,
        longest,
        shortest,
        shortest_length: edges[shortest],
        longest_length: edges[longest],
    }
}

impl Shape {
    fn sliver(&self) -> bool { self.height <= self.grid }
}

/// Known bytes of the vertex-to-triangle table built when there is something to mend.
fn table_bytes(points: usize, triangles: usize) -> u64 {
    (points as u64 + 1) * std::mem::size_of::<Vec<u32>>() as u64 + triangles as u64 * 3 * 2 * 4
}

/// Remove the triangles whose height is at most `step` times their largest coordinate (`f64::EPSILON` or
/// `f32::EPSILON` times a few: what the number format cannot tell from zero). `check` is called regularly
/// so a caller can cancel, and `admit` with the bytes of the working table before it is allocated.
pub fn mend(
    points: &mut [[f64; 3]],
    triangles: &mut Vec<[u32; 3]>,
    step: f64,
    mut check: impl FnMut() -> Result<()>,
    mut admit: impl FnMut(u64) -> Result<()>,
) -> Result<Report> {
    let mut report = Report::default();
    let count = points.len();
    let mut queue = Vec::new();
    for (index, triangle) in triangles.iter_mut().enumerate() {
        if index % 1024 == 0 { check()?; }
        if triangle.iter().any(|i| *i as usize >= count) { return Err(Error::Invalid("mesh face index")); }
        if triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[0] == triangle[2] {
            *triangle = DEAD;
            report.removed += 1;
        } else if shape(points, *triangle, step).sliver() {
            queue.push(index as u32);
        }
    }
    if !queue.is_empty() {
        admit(table_bytes(count, triangles.len()))?;
        let mut mender = Mender::new(points, triangles, step)?;
        // Every step removes a triangle or makes the worse of two thicker; the bound only guards
        // against rounding making two flips undo each other for ever.
        let mut steps = queue.len().saturating_mul(32).saturating_add(1024);
        // Work from the last found: a mended neighbourhood is finished before the next one starts.
        let mut stuck = Vec::new();
        loop {
            let before = report;
            while let Some(index) = queue.pop() {
                if steps % 1024 == 0 { check()?; }
                steps = match steps.checked_sub(1) { Some(left) => left, None => break };
                if !mender.mend(index, &mut queue, &mut report) { stuck.push(index); }
            }
            // What could not be mended may be free now that its neighbours changed.
            if report == before || steps == 0 { break; }
            std::mem::swap(&mut queue, &mut stuck);
        }
        drop(mender);
        for (index, triangle) in triangles.iter().enumerate() {
            if index % 1024 == 0 { check()?; }
            if *triangle != DEAD && shape(points, *triangle, step).sliver() { report.kept += 1; }
        }
    }
    if report.removed > 0 { triangles.retain(|t| *t != DEAD); }
    Ok(report)
}

struct Mender<'a> {
    points: &'a mut [[f64; 3]],
    triangles: &'a mut [[u32; 3]],
    /// Live triangles around each vertex.
    around: Vec<Vec<u32>>,
    step: f64,
}

impl<'a> Mender<'a> {
    fn new(points: &'a mut [[f64; 3]], triangles: &'a mut [[u32; 3]], step: f64) -> Result<Self> {
        let mut around: Vec<Vec<u32>> = Vec::new();
        around.try_reserve_exact(points.len()).map_err(|_| Error::Budget("mesh repair"))?;
        around.resize_with(points.len(), Vec::new);
        for (index, triangle) in triangles.iter().enumerate() {
            if *triangle == DEAD { continue; }
            for corner in triangle {
                let list = &mut around[*corner as usize];
                list.try_reserve(1).map_err(|_| Error::Budget("mesh repair"))?;
                list.push(index as u32);
            }
        }
        Ok(Self { points, triangles, around, step })
    }

    fn sharing(&self, a: u32, b: u32) -> impl Iterator<Item = u32> + '_ {
        self.around[a as usize].iter().copied().filter(move |t| self.triangles[*t as usize].contains(&b))
    }

    fn remove(&mut self, index: u32, report: &mut Report) {
        for corner in self.triangles[index as usize] {
            self.around[corner as usize].retain(|t| *t != index);
        }
        self.triangles[index as usize] = DEAD;
        report.removed += 1;
    }

    fn replace(&mut self, index: u32, triangle: [u32; 3]) {
        for corner in self.triangles[index as usize] {
            self.around[corner as usize].retain(|t| *t != index);
        }
        for corner in triangle { self.around[corner as usize].push(index); }
        self.triangles[index as usize] = triangle;
    }

    /// `false` when the sliver has to stay for now.
    fn mend(&mut self, index: u32, queue: &mut Vec<u32>, report: &mut Report) -> bool {
        let triangle = self.triangles[index as usize];
        if triangle == DEAD { return true; }
        let form = shape(self.points, triangle, self.step);
        if !form.sliver() { return true; }
        let corner = |i: usize| triangle[i % 3];
        if form.shortest_length <= form.grid
            && self.collapse(corner(form.shortest), corner(form.shortest + 1), queue, report) { return true; }
        // `u → v` is the longest edge and `w` lies on it.
        let (u, v, w) = (corner(form.longest), corner(form.longest + 1), corner(form.longest + 2));
        let mut others = self.sharing(u, v).filter(|t| *t != index);
        let (other, more) = (others.next(), others.next().is_some());
        drop(others);
        let Some(other) = other else {
            self.remove(index, report);
            return true;
        };
        if more { return false; }
        let far = self.triangles[other as usize];
        let Some(at) = (0..3).find(|i| far[*i] == v && far[(*i + 1) % 3] == u) else { return false };
        let d = far[(at + 2) % 3];
        if d == w {
            // Two triangles lying on each other with the same three corners: an empty fold.
            self.remove(index, report);
            self.remove(other, report);
            return true;
        }
        if self.sharing(w, d).next().is_some() { return false; }
        let (first, second) = ([w, u, d], [d, v, w]);
        let before = shape(self.points, far, self.step);
        let (a, b) = (shape(self.points, first, self.step), shape(self.points, second, self.step));
        // Better: the thinner of the two gets thicker. Among points all on one line nothing does, and the
        // shorter diagonal leads out.
        let thicker = a.height.min(b.height) > form.height.min(before.height);
        let shorter = before.sliver() && length(sub(self.points[w as usize], self.points[d as usize])) < form.longest_length;
        if !thicker && !shorter { return false; }
        // The surface must keep facing the same way.
        if !before.sliver() && [&a, &b].iter().any(|new| !new.sliver() && dot(new.normal, before.normal) <= 0.0) { return false; }
        self.replace(index, first);
        self.replace(other, second);
        report.flipped += 1;
        if a.sliver() { queue.push(index); }
        if b.sliver() { queue.push(other); }
        true
    }

    /// Merge `b` into `a` when that removes only the triangles on the edge between them.
    fn collapse(&mut self, a: u32, b: u32, queue: &mut Vec<u32>, report: &mut Report) -> bool {
        let shared: Vec<u32> = self.sharing(a, b).collect();
        // On a closed or open manifold the ends of an edge have no common neighbour but the third
        // corners of its triangles; otherwise the merge would pinch the surface.
        let ring = |v: u32| {
            let mut ring: Vec<u32> = self.around[v as usize].iter()
                .flat_map(|t| self.triangles[*t as usize]).filter(|i| *i != v).collect();
            ring.sort_unstable();
            ring.dedup();
            ring
        };
        let (near, far) = (ring(a), ring(b));
        let common = near.iter().filter(|i| far.binary_search(i).is_ok()).count();
        if shared.len() > 2 || common != shared.len() { return false; }
        // Two borders meeting at an inner edge would be pinched as well.
        let border = |v: u32, ring: &[u32]| ring.iter().any(|i| self.sharing(v, *i).count() == 1);
        if shared.len() == 2 && border(a, &near) && border(b, &far) { return false; }
        // A tetrahedron-sized rest would fold onto itself.
        if shared.len() == 2 && near.len() <= 3 && far.len() <= 3 { return false; }
        for index in shared { self.remove(index, report); }
        for index in std::mem::take(&mut self.around[b as usize]) {
            for corner in &mut self.triangles[index as usize] { if *corner == b { *corner = a; } }
            self.around[a as usize].push(index);
            if shape(self.points, self.triangles[index as usize], self.step).sliver() { queue.push(index); }
        }
        true
    }
}
