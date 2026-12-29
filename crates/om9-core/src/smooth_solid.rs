// SPDX-License-Identifier: LGPL-2.1-or-later
//! The smooth faces behind a metal body that is kept as a mesh.
//!
//! Prongs, bezels, gallery rails, beads and cutters are swept or revolved: their mesh is a grid
//! of points, one section after another. This module finds that grid again and puts smooth
//! surfaces through its points, broken only where the body has a real edge, so a Boolean can
//! join the setting to the ring as one solid without facets. Blocks and other flat-sided bodies
//! get one planar face per side. Neighbouring faces share the same edge curves exactly.
use crate::error::{Error, Result};
use crate::geometry::{Mesh, NurbsCurve, NurbsSurface, Point3};
use std::collections::HashMap;

/// One face: its surface and, for a flat end or side, the closed loops that bound it.
pub type Face = (NurbsSurface, Vec<Vec<NurbsCurve>>);

/// Sides a flat-sided body may have before it counts as a faceted picture of a curved one.
const MAX_FLAT_SIDES: usize = 160;
/// A turn sharper than this between two neighbouring segments is an edge of the body.
const SHARP_DEG: f64 = 20.0;
/// How far, in millimetres, a smooth line may pass from a point it leaves out. Fewer spans make
/// the Boolean that follows many times faster.
const SPARE_MM: f64 = 1.0e-3;

fn sub(a: Point3, b: Point3) -> Point3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn dot(a: Point3, b: Point3) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn cross(a: Point3, b: Point3) -> Point3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: Point3) -> f64 { dot(a, a).sqrt() }
fn along(a: Point3, d: Point3, t: f64) -> Point3 { [a[0] + d[0] * t, a[1] + d[1] * t, a[2] + d[2] * t] }

/// The faces of one closed body.
pub fn smooth_faces(mesh: &Mesh) -> Result<Vec<Face>> {
    let polygons = polygons(mesh)?;
    if let Some(grid) = Grid::find(&mesh.vertices, &polygons) {
        return grid.faces();
    }
    flat_faces(&mesh.vertices, &polygons)
}

/// The faces of the mesh, with runs of triangles fanned from one corner put back together where
/// they are flat (a body that was triangulated keeps the fan order of the face it came from).
fn polygons(mesh: &Mesh) -> Result<Vec<Vec<u32>>> {
    let count = mesh.vertices.len();
    if mesh.faces.iter().any(|face| face.len() < 3 || face.iter().any(|index| *index as usize >= count)) {
        return Err(Error::Invalid("mesh face"));
    }
    if mesh.faces.iter().any(|face| face.len() != 3) { return Ok(mesh.faces.clone()); }
    // Only pairs that make a quad are joined here; a whole flat end is found as a fan or as
    // a polygon later.
    let mut out: Vec<Vec<u32>> = Vec::with_capacity(mesh.faces.len());
    let mut open = false;
    for face in &mesh.faces {
        if open && let Some(last) = out.last_mut()
            && last[0] == face[0] && last[last.len() - 1] == face[1] {
            last.push(face[2]);
            continue;
        }
        // The same fan turned over.
        if open && let Some(last) = out.last_mut() && last[0] == face[0] && last[1] == face[2] {
            last.insert(1, face[1]);
            continue;
        }
        out.push(face.clone());
        open = true;
    }
    Ok(out)
}

enum End { Closed, Flat, Apex(Point3) }

/// The points of a swept or revolved body: closed sections, one per row.
struct Grid { rows: Vec<Vec<Point3>>, closed: bool, first: End, last: End }

impl Grid {
    fn find(vertices: &[Point3], faces: &[Vec<u32>]) -> Option<Self> {
        let mut sides: HashMap<(u32, u32), usize> = HashMap::with_capacity(faces.len() * 4);
        for (index, face) in faces.iter().enumerate() {
            for k in 0..face.len() {
                if sides.insert((face[k], face[(k + 1) % face.len()]), index).is_some() { return None; }
            }
        }
        // The quad on the other side of `a -> b`, turned so that it starts at `b`.
        let quad = |a: u32, b: u32| -> Option<[u32; 4]> {
            let face = &faces[*sides.get(&(b, a))?];
            if face.len() != 4 { return None; }
            let k = face.iter().position(|index| *index == b)?;
            Some(std::array::from_fn(|i| face[(k + i) % 4]))
        };
        let start = faces.iter().find_map(|face| {
            if face.len() != 4 { return None; }
            (0..4).find(|k| face[*k].abs_diff(face[(*k + 1) % 4]) == 1)
                .map(|k| std::array::from_fn::<u32, 4, _>(|i| face[(k + i) % 4]))
        })?;
        // The closed strip of quads through a quad, along its first side.
        let strip = |first: [u32; 4]| -> Option<Vec<[u32; 4]>> {
            let mut out = vec![first];
            loop {
                let [_, b, c, _] = *out.last()?;
                let [_, _, x, y] = quad(b, c).map(|[c, b, x, y]| [c, b, x, y])?;
                let next = [b, x, y, c];
                if next == first { return (out.len() >= 3).then_some(out); }
                if out.len() > faces.len() { return None; }
                out.push(next);
            }
        };
        let mut used = 0usize;
        let first = strip(start)?;
        used += first.len();
        let mut rows: Vec<Vec<u32>> = vec![first.iter().map(|q| q[0]).collect(), first.iter().map(|q| q[3]).collect()];
        let count = first.len();
        // Whether the faces beyond a row are more of the grid: not when one polygon closes it.
        let single = |a: (u32, u32), b: (u32, u32)| sides.get(&a).is_some() && sides.get(&a) == sides.get(&b);
        let mut closed = false;
        loop {
            let row = rows.last()?;
            if rows.len() > 2 && *row == rows[0] { closed = true; rows.pop(); break; }
            let (a, b, c) = (row[0], row[1], row[2]);
            if single((a, b), (b, c)) { break; }
            // The strip below runs a -> b along its far side backwards: the next quad holds a -> b.
            let Some(next) = quad(b, a) else { break };
            let next = strip(next)?;
            if next.len() != count || next.iter().zip(row).any(|(q, index)| q[0] != *index) { return None; }
            used += next.len();
            if used > faces.len() { return None; }
            rows.push(next.iter().map(|q| q[3]).collect());
        }
        if !closed {
            loop {
                let row = rows[0].clone();
                let (a, b, c) = (row[0], row[1], row[2]);
                if single((b, a), (c, b)) { break; }
                let Some([_, _, x, y]) = quad(a, b) else { break };
                let next = strip([x, y, b, a])?;
                if next.len() != count || next.iter().zip(&row).any(|(q, index)| q[3] != *index) { return None; }
                used += next.len();
                if used > faces.len() { return None; }
                rows.insert(0, next.iter().map(|q| q[0]).collect());
            }
        }
        let mut close = |row: &[u32], forward: bool| -> Option<End> {
            let side = |k: usize| {
                let (a, b) = (row[k], row[(k + 1) % count]);
                sides.get(&if forward { (a, b) } else { (b, a) }).copied()
            };
            let points: Vec<Point3> = row.iter().map(|index| vertices[*index as usize]).collect();
            let face = side(0)?;
            if faces[face].len() == count && (1..count).all(|k| side(k) == Some(face)) {
                used += 1;
                if flat(&points, None) { return Some(End::Flat); }
                // A foot shaped to a finger rail: a shallow hollow closed over its middle.
                let (middle, normal, size) = frame(&points);
                let depth = points.iter().map(|p| dot(sub(*p, middle), normal).abs()).fold(0.0, f64::max);
                return (depth < 0.2 * size).then_some(End::Apex(middle));
            }
            // A flat end of several faces that only use the points of the row.
            let own = |face: usize| faces[face].iter().all(|index| row.contains(index));
            if own(face) {
                let mut end = std::collections::BTreeSet::new();
                let mut open = vec![face];
                while let Some(face) = open.pop() {
                    if !own(face) || !end.insert(face) { continue; }
                    let face = &faces[face];
                    open.extend((0..face.len()).filter_map(|k| sides.get(&(face[(k + 1) % face.len()], face[k])).copied()));
                }
                used += end.len();
                return ((0..count).all(|k| side(k).is_some_and(|face| end.contains(&face))) && flat(&points, None)).then_some(End::Flat);
            }
            let apex = *faces[face].iter().find(|index| !row.contains(index))?;
            for k in 0..count {
                let face = &faces[side(k)?];
                if face.len() != 3 || !face.contains(&apex) { return None; }
            }
            used += count;
            let apex = vertices[apex as usize];
            Some(if flat(&points, Some(apex)) { End::Flat } else { End::Apex(apex) })
        };
        let (first, last) = if closed { (End::Closed, End::Closed) } else {
            (close(&rows[0].clone(), false)?, close(&rows[rows.len() - 1].clone(), true)?)
        };
        if used != faces.len() { return None; }
        let rows = rows.iter().map(|row| row.iter().map(|index| vertices[*index as usize]).collect()).collect();
        Some(Self { rows, closed, first, last })
    }

    fn faces(mut self) -> Result<Vec<Face>> {
        let count = self.rows[0].len();
        let flat_ends = [matches!(self.first, End::Flat), matches!(self.last, End::Flat)];
        if let End::Apex(apex) = self.first { self.rows.insert(0, vec![apex; count]); }
        if let End::Apex(apex) = self.last { self.rows.push(vec![apex; count]); }
        let columns: Vec<Vec<Point3>> = (0..count).map(|k| self.rows.iter().map(|row| row[k]).collect()).collect();
        let around = runs(&self.rows, true)?;
        let path = runs(&columns, self.closed)?;
        let mut out = Vec::with_capacity(around.len() * path.len() + 2);
        for u in &path {
            for v in &around { out.push((surface(&self.rows, u, v), Vec::new())); }
        }
        for (wanted, row) in flat_ends.into_iter().zip([&self.rows[0], &self.rows[self.rows.len() - 1]]) {
            if wanted {
                let edge: Vec<NurbsCurve> = around.iter().map(|run| run.curve(row)).collect();
                out.push((plane(row)?, vec![edge]));
            }
        }
        Ok(out)
    }
}

/// Whether the points, and the other one, lie in one plane.
fn flat(points: &[Point3], other: Option<Point3>) -> bool {
    let (centre, normal, size) = frame(points);
    size > 0.0 && points.iter().copied().chain(other).all(|p| dot(sub(p, centre), normal).abs() <= 1.0e-6 * size.max(1.0))
}

/// Centre, unit normal and size of a closed loop.
fn frame(points: &[Point3]) -> (Point3, Point3, f64) {
    let n = points.len() as f64;
    let centre: Point3 = std::array::from_fn(|i| points.iter().map(|p| p[i]).sum::<f64>() / n);
    let mut normal = [0.0; 3];
    for k in 0..points.len() {
        normal = along(normal, cross(sub(points[k], centre), sub(points[(k + 1) % points.len()], centre)), 1.0);
    }
    let length = norm(normal);
    let size = points.iter().map(|p| norm(sub(*p, centre))).fold(0.0, f64::max);
    if length <= 1.0e-14 { return (centre, [0.0; 3], 0.0); }
    (centre, normal.map(|v| v / length), size)
}

/// A square of the plane of a loop, larger than the loop.
fn plane(points: &[Point3]) -> Result<NurbsSurface> {
    let (centre, normal, size) = frame(points);
    if size <= 0.0 { return Err(Error::Invalid("flat side of a body")); }
    let guide = if normal[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let x = cross(guide, normal);
    let x = x.map(|v| v / norm(x));
    let y = cross(normal, x);
    let half = size * 1.5;
    let corner = |a: f64, b: f64| along(along(centre, x, a * half), y, b * half);
    Ok(NurbsSurface {
        degree: [1, 1], size: [2, 2],
        poles: vec![corner(-1.0, -1.0), corner(-1.0, 1.0), corner(1.0, -1.0), corner(1.0, 1.0)],
        weights: vec![1.0; 4],
        knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
        domain: [[0.0, 1.0]; 2], periodic: [false; 2], reversed: false,
    })
}

/// A stretch of the grid between two edges of the body, as the matrix that turns the points at
/// its nodes into the poles of a curve through them.
struct Run { nodes: Vec<usize>, degree: usize, knots: Vec<f64>, poles: Vec<Vec<f64>>, weights: Vec<f64> }

impl Run {
    fn apply(&self, line: &[Point3]) -> Vec<Point3> {
        self.poles.iter().map(|weights| {
            let mut out = [0.0; 3];
            for (weight, node) in weights.iter().zip(&self.nodes) { out = along(out, line[*node], *weight); }
            out
        }).collect()
    }
    fn curve(&self, line: &[Point3]) -> NurbsCurve {
        let poles = self.apply(line);
        NurbsCurve { degree: self.degree, weights: self.weights.clone(), poles, knots: self.knots.clone(),
            domain: [0.0, 1.0], periodic: false, reversed: false, seam: None }
    }
}

fn surface(rows: &[Vec<Point3>], u: &Run, v: &Run) -> NurbsSurface {
    // Poles along the section for every row the run uses, then across the rows.
    let sections: Vec<Vec<Point3>> = u.nodes.iter().map(|row| v.apply(&rows[*row % rows.len()])).collect();
    let mut poles = Vec::with_capacity(u.poles.len() * v.poles.len());
    let weights = u.weights.iter().flat_map(|a| v.weights.iter().map(move |b| a * b)).collect();
    for weights in &u.poles {
        for k in 0..v.poles.len() {
            let mut out = [0.0; 3];
            for (weight, section) in weights.iter().zip(&sections) { out = along(out, section[k], *weight); }
            poles.push(out);
        }
    }
    NurbsSurface { degree: [u.degree, v.degree], size: [u.poles.len(), v.poles.len()],
        weights, poles, knots: [u.knots.clone(), v.knots.clone()],
        domain: [[0.0, 1.0]; 2], periodic: [false; 2], reversed: false }
}

/// Break the lines of the grid at the edges of the body: where any of them turns sharply, or
/// where a long straight stretch meets a finely divided one.
fn runs(lines: &[Vec<Point3>], closed: bool) -> Result<Vec<Run>> {
    let n = lines[0].len();
    let segments = if closed { n } else { n - 1 };
    // Twelve or more points evenly round a circle are a circle, however coarsely it is divided:
    // the sixteen corners of a small prong are no edges.
    if closed && n >= 12 && let Some(runs) = conics(lines) { return Ok(runs); }
    let mut steps = vec![0.0; segments];
    for line in lines {
        for (k, step) in steps.iter_mut().enumerate() { *step += norm(sub(line[(k + 1) % n], line[k])) / lines.len() as f64; }
    }
    if steps.iter().any(|step| *step <= 1.0e-9) { return Err(Error::Invalid("repeated point in a body")); }
    let mut turns = vec![0.0_f64; n];
    for line in lines {
        for (k, turn) in turns.iter_mut().enumerate() {
            if !closed && (k == 0 || k == n - 1) { continue; }
            let (a, b) = (sub(line[k], line[(k + n - 1) % n]), sub(line[(k + 1) % n], line[k]));
            let size = norm(a) * norm(b);
            if size > 1.0e-18 { *turn = turn.max((dot(a, b) / size).clamp(-1.0, 1.0).acos().to_degrees()); }
        }
    }
    let sharp = |k: usize| {
        let (before, after) = (steps[(k + n - 1) % n], steps[k % segments]);
        let near = turns[(k + n - 1) % n].max(turns[(k + 1) % n]);
        turns[k] > SHARP_DEG || (turns[k] > 8.0 && turns[k] > 2.5 * near)
            || (turns.iter().any(|turn| *turn > 1.0e-3) && before.max(after) > 3.0 * before.min(after))
    };
    let mut breaks: Vec<usize> = if closed { (0..n).filter(|k| sharp(*k)).collect() } else {
        std::iter::once(0).chain((1..n - 1).filter(|k| sharp(*k))).chain([n - 1]).collect()
    };
    let round = closed && breaks.is_empty();
    if round {
        if let Some(runs) = conics(lines) { return Ok(runs); }
        return Ok(loop_runs(lines, &steps));
    }
    // A loop with one edge is cut in two so that no face meets itself along a seam.
    if closed && breaks.len() == 1 { breaks = vec![breaks[0], (breaks[0] + n / 2) % n]; breaks.sort_unstable(); }
    let count = if closed { breaks.len() } else { breaks.len() - 1 };
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let from = breaks[index];
        let mut to = breaks[(index + 1) % breaks.len()];
        if to <= from { to += n; }
        let nodes: Vec<usize> = (from..=to).map(|k| k % n).collect();
        let spans: Vec<f64> = (from..to).map(|k| steps[k % segments]).collect();
        let straight = lines.iter().all(|line| {
            let (a, b) = (line[nodes[0]], line[nodes[nodes.len() - 1]]);
            let d = sub(b, a);
            let size = norm(d);
            let mut last = 0.0;
            nodes.iter().all(|node| {
                let p = sub(line[*node], a);
                if size <= 1.0e-12 { return norm(p) <= 1.0e-9; }
                let t = dot(p, d) / size;
                let ok = t >= last - 1.0e-9 && norm(along(p, d, -t / size)) <= 1.0e-7;
                last = t;
                ok
            })
        }) && evenly(lines, &nodes);
        out.push(if nodes.len() == 2 || straight {
            let ends = vec![nodes[0], nodes[nodes.len() - 1]];
            Run { nodes: ends, degree: 1, knots: vec![0.0, 0.0, 1.0, 1.0], poles: vec![vec![1.0, 0.0], vec![0.0, 1.0]], weights: vec![1.0; 2] }
        } else {
            open_run(lines, &nodes, &spans)
        });
    }
    Ok(out)
}

/// Whether the points of a straight stretch divide it alike on every line, so that dropping
/// them keeps the surface.
fn evenly(lines: &[Vec<Point3>], nodes: &[usize]) -> bool {
    let shares = |line: &Vec<Point3>| -> Option<Vec<f64>> {
        let whole = norm(sub(line[nodes[nodes.len() - 1]], line[nodes[0]]));
        (whole > 1.0e-12).then(|| nodes.iter().map(|node| norm(sub(line[*node], line[nodes[0]])) / whole).collect())
    };
    let mut first: Option<Vec<f64>> = None;
    lines.iter().filter_map(shares).all(|share| match &first {
        None => { first = Some(share); true }
        Some(first) => first.iter().zip(&share).all(|(a, b)| (a - b).abs() <= 1.0e-6),
    })
}

/// Round loops whose lines are all circles or ellipses divided evenly: exact quarter arcs.
fn conics(lines: &[Vec<Point3>]) -> Option<Vec<Run>> {
    let n = lines[0].len();
    if n < 8 || n % 4 != 0 { return None; }
    let quarter = n / 4;
    let exact = lines.iter().all(|line| {
        let centre: Point3 = std::array::from_fn(|i| (line[0][i] + line[2 * quarter][i]) * 0.5);
        let (a, b) = (sub(line[0], centre), sub(line[quarter], centre));
        line.iter().enumerate().all(|(k, point)| {
            let (sin, cos) = (std::f64::consts::TAU * k as f64 / n as f64).sin_cos();
            norm(sub(*point, along(along(centre, a, cos), b, sin))) <= 1.0e-6
        })
    });
    if !exact { return None; }
    // Two half turns, each over the four quarter points of the loop.
    let nodes = vec![0, quarter, 2 * quarter, 3 * quarter];
    let corner = |from: usize| -> Vec<f64> {
        // Start plus end of the quarter, less the centre.
        let mut weights = vec![0.0; 4];
        weights[from] += 0.5;
        weights[(from + 2) % 4] -= 0.5;
        weights[(from + 1) % 4] += 1.0;
        weights
    };
    let point = |k: usize| -> Vec<f64> { (0..4).map(|j| if j == k % 4 { 1.0 } else { 0.0 }).collect() };
    let half = std::f64::consts::FRAC_1_SQRT_2;
    Some([0, 2].into_iter().map(|from| Run {
        nodes: nodes.clone(), degree: 2, knots: vec![0.0, 0.0, 0.0, 0.5, 0.5, 1.0, 1.0, 1.0],
        poles: vec![point(from), corner(from), point(from + 1), corner((from + 1) % 4), point(from + 2)],
        weights: vec![1.0, half, 1.0, half, 1.0],
    }).collect())
}

/// How many of `segments` pieces to try, from few to all.
fn counts(segments: usize) -> impl Iterator<Item = usize> {
    [2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96].into_iter().filter(move |count| *count < segments).chain([segments])
}

/// A whole smooth loop as two runs over one closed cubic.
fn loop_runs(lines: &[Vec<Point3>], steps: &[f64]) -> Vec<Run> {
    let n = steps.len();
    let middle = n / 2;
    let mut runs = Vec::new();
    for count in counts(middle.max(n - middle)).filter(|count| *count > 3 || n < 8) {
        let half = |from: usize, size: usize| (0..count.min(size)).map(move |k| from + (k * size + count.min(size) / 2) / count.min(size));
        let mut nodes: Vec<usize> = half(0, middle).chain(half(middle, n - middle)).collect();
        nodes.dedup();
        let spans = widths(&nodes, steps, n);
        let slopes = periodic_slopes(&spans);
        let split = nodes.iter().position(|node| *node == middle).expect("half of the loop");
        let whole = count >= middle.max(n - middle);
        if !whole && !passes(lines, &nodes, &spans, &slopes, steps) { continue; }
        let size = nodes.len();
        let run = |from: usize, to: usize| {
            let at: Vec<usize> = (from..=to).map(|k| k % size).collect();
            let rows: Vec<Vec<f64>> = at.iter().map(|k| slopes[*k].clone()).collect();
            cubic(nodes.clone(), &at, &rows, &spans[from..to])
        };
        runs = vec![run(0, split), run(split, size)];
        break;
    }
    runs
}

/// A stretch between two edges as a cubic through as few of its points as will do.
fn open_run(lines: &[Vec<Point3>], nodes: &[usize], steps: &[f64]) -> Run {
    let segments = steps.len();
    let stretch: Vec<Vec<Point3>> = lines.iter().map(|line| nodes.iter().map(|node| line[*node]).collect()).collect();
    for count in counts(segments) {
        let picks: Vec<usize> = (0..=count).map(|k| (k * segments + count / 2) / count).collect();
        let spans: Vec<f64> = picks.windows(2).map(|pair| steps[pair[0]..pair[1]].iter().sum()).collect();
        let slopes = open_slopes(&spans);
        if count < segments && !passes(&stretch, &picks, &spans, &slopes, steps) { continue; }
        let at: Vec<usize> = (0..picks.len()).collect();
        return cubic(picks.iter().map(|pick| nodes[*pick]).collect(), &at, &slopes, &spans);
    }
    unreachable!("the last count takes every point")
}

/// Lengths between neighbouring nodes of a loop.
fn widths(nodes: &[usize], steps: &[f64], n: usize) -> Vec<f64> {
    (0..nodes.len()).map(|k| {
        let (from, to) = (nodes[k], if k + 1 < nodes.len() { nodes[k + 1] } else { nodes[0] + n });
        (from..to).map(|i| steps[i % n]).sum()
    }).collect()
}

/// Whether the cubic through `nodes` also passes by the points between them.
fn passes(lines: &[Vec<Point3>], nodes: &[usize], spans: &[f64], slopes: &[Vec<f64>], steps: &[f64]) -> bool {
    lines.iter().all(|line| {
        let slope = |k: usize| {
            let mut out = [0.0; 3];
            for (weight, node) in slopes[k].iter().zip(nodes) { out = along(out, line[*node], *weight); }
            out
        };
        (0..spans.len()).all(|k| {
            let next = (k + 1) % nodes.len();
            let to = if next == 0 { line.len() } else { nodes[next] };
            let (a, b) = (line[nodes[k]], line[nodes[next]]);
            if to == nodes[k] + 1 { return true; }
            let (da, db) = (slope(k), slope(next));
            let h = spans[k];
            let mut t = 0.0;
            (nodes[k] + 1..to).all(|i| {
                t += steps[i - 1] / h;
                let (t2, t3) = (t * t, t * t * t);
                let mut p = [0.0; 3];
                for (point, weight) in [(a, 2.0 * t3 - 3.0 * t2 + 1.0), (da, (t3 - 2.0 * t2 + t) * h),
                    (b, 3.0 * t2 - 2.0 * t3), (db, (t3 - t2) * h)] { p = along(p, point, weight); }
                norm(sub(p, line[i])) <= SPARE_MM
            })
        })
    })
}

/// A cubic through some nodes, twice differentiable, in Bezier pieces with double knots.
/// `slopes` are weights over all of `nodes`, one row for each point `at` that the run passes.
fn cubic(nodes: Vec<usize>, at: &[usize], slopes: &[Vec<f64>], spans: &[f64]) -> Run {
    let pole = |k: usize, step: f64| -> Vec<f64> {
        let mut weights: Vec<f64> = slopes[k].iter().map(|slope| slope * step / 3.0).collect();
        weights[at[k]] += 1.0;
        weights
    };
    let total: f64 = spans.iter().sum();
    let mut poles = vec![pole(0, 0.0)];
    let mut knots = vec![0.0; 4];
    let mut t = 0.0;
    for (k, span) in spans.iter().enumerate() {
        poles.push(pole(k, *span));
        poles.push(pole(k + 1, -*span));
        t += span;
        if k + 1 < spans.len() { knots.extend([t / total; 2]); }
    }
    poles.push(pole(at.len() - 1, 0.0));
    knots.extend([1.0; 4]);
    Run { nodes, degree: 3, knots, weights: vec![1.0; poles.len()], poles }
}

/// Slopes of the twice differentiable closed cubic through a loop of points, as weights of them.
fn periodic_slopes(steps: &[f64]) -> Vec<Vec<f64>> {
    let n = steps.len();
    let (mut a, mut b) = (vec![vec![0.0; n]; n], vec![vec![0.0; n]; n]);
    for k in 0..n {
        let (h0, h1) = (steps[(k + n - 1) % n], steps[k]);
        let (before, after) = ((k + n - 1) % n, (k + 1) % n);
        a[k][before] += h1;
        a[k][k] += 2.0 * (h0 + h1);
        a[k][after] += h0;
        b[k][after] += 3.0 * h0 / h1;
        b[k][k] += 3.0 * (h1 / h0 - h0 / h1);
        b[k][before] -= 3.0 * h1 / h0;
    }
    solve(a, b)
}

fn open_slopes(spans: &[f64]) -> Vec<Vec<f64>> {
    let n = spans.len() + 1;
    let mut t = vec![0.0];
    for span in spans { t.push(t[t.len() - 1] + span); }
    let (mut a, mut b) = (vec![vec![0.0; n]; n], vec![vec![0.0; n]; n]);
    for k in 1..n - 1 {
        let (h0, h1) = (spans[k - 1], spans[k]);
        a[k][k - 1] = h1;
        a[k][k] = 2.0 * (h0 + h1);
        a[k][k + 1] = h0;
        b[k][k + 1] = 3.0 * h0 / h1;
        b[k][k] = 3.0 * (h1 / h0 - h0 / h1);
        b[k][k - 1] = -3.0 * h1 / h0;
    }
    // The end slope of the polynomial through the (up to five) points next to the end.
    let near = n.min(5);
    for (row, points) in [(0, (0..near).collect::<Vec<_>>()), (n - 1, (n - near..n).rev().collect())] {
        a[row][row] = 1.0;
        let x = t[row];
        for i in &points {
            let mut slope = 0.0;
            if *i == row {
                for j in points.iter().filter(|j| *j != i) { slope += 1.0 / (x - t[*j]); }
            } else {
                slope = 1.0 / (t[*i] - x);
                for j in points.iter().filter(|j| *j != i && **j != row) { slope *= (x - t[*j]) / (t[*i] - t[*j]); }
            }
            b[row][*i] = slope;
        }
    }
    solve(a, b)
}

/// Gauss elimination without pivoting: the matrices above are diagonally dominant.
fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<Vec<f64>>) -> Vec<Vec<f64>> {
    let n = a.len();
    for col in 0..n {
        let (pivot_a, pivot_b) = (a[col].clone(), b[col].clone());
        for row in col + 1..n {
            let f = a[row][col] / pivot_a[col];
            if f == 0.0 { continue; }
            for k in col..n { a[row][k] -= f * pivot_a[k]; }
            for k in 0..n { b[row][k] -= f * pivot_b[k]; }
        }
    }
    for row in (0..n).rev() {
        for below in row + 1..n {
            let f = a[row][below];
            if f == 0.0 { continue; }
            let known = b[below].clone();
            for k in 0..n { b[row][k] -= f * known[k]; }
        }
        for value in &mut b[row] { *value /= a[row][row]; }
    }
    b
}

/// One planar face per side of a flat-sided body.
fn flat_faces(vertices: &[Point3], faces: &[Vec<u32>]) -> Result<Vec<Face>> {
    let refuse = Error::Unsupported("a faceted mesh as a solid");
    let mut sides: HashMap<(u32, u32), usize> = HashMap::with_capacity(faces.len() * 3);
    for (index, face) in faces.iter().enumerate() {
        for k in 0..face.len() {
            if sides.insert((face[k], face[(k + 1) % face.len()]), index).is_some() { return Err(refuse); }
        }
    }
    let normals: Vec<Point3> = faces.iter()
        .map(|face| frame(&face.iter().map(|index| vertices[*index as usize]).collect::<Vec<_>>()).1).collect();
    let mut side = vec![usize::MAX; faces.len()];
    let mut count = 0;
    for seed in 0..faces.len() {
        if side[seed] != usize::MAX { continue; }
        if count == MAX_FLAT_SIDES { return Err(refuse); }
        side[seed] = count;
        let mut open = vec![seed];
        while let Some(face) = open.pop() {
            let polygon = &faces[face];
            for k in 0..polygon.len() {
                let next = *sides.get(&(polygon[(k + 1) % polygon.len()], polygon[k])).ok_or(Error::Invalid("open body"))?;
                if side[next] == usize::MAX && norm(cross(normals[seed], normals[next])) < 1.0e-7 && dot(normals[seed], normals[next]) > 0.0 {
                    side[next] = count;
                    open.push(next);
                }
            }
        }
        count += 1;
    }
    let mut out = Vec::with_capacity(count);
    for wanted in 0..count {
        // Walk the border of the side into loops.
        let mut next: HashMap<u32, u32> = HashMap::new();
        for (index, face) in faces.iter().enumerate().filter(|(index, _)| side[*index] == wanted) {
            for k in 0..face.len() {
                let (a, b) = (face[k], face[(k + 1) % face.len()]);
                if side[sides[&(b, a)]] != side[index] && next.insert(a, b).is_some() { return Err(refuse); }
            }
        }
        let mut loops: Vec<Vec<Point3>> = Vec::new();
        while let Some(start) = next.keys().min().copied() {
            let mut ring = Vec::new();
            let mut at = start;
            while let Some(following) = next.remove(&at) { ring.push(vertices[at as usize]); at = following; }
            if at != start || ring.len() < 3 { return Err(refuse); }
            loops.push(ring);
        }
        loops.sort_by(|a, b| frame(b).2.total_cmp(&frame(a).2));
        let outer = loops.first().ok_or(refuse.clone())?;
        let surface = plane(outer)?;
        let loops = loops.iter().map(|ring| (0..ring.len()).map(|k| line(ring[k], ring[(k + 1) % ring.len()])).collect()).collect();
        out.push((surface, loops));
    }
    Ok(out)
}

fn line(a: Point3, b: Point3) -> NurbsCurve {
    NurbsCurve { degree: 1, poles: vec![a, b], weights: vec![1.0; 2], knots: vec![0.0, 0.0, 1.0, 1.0],
        domain: [0.0, 1.0], periodic: false, reversed: false, seam: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(surface: &NurbsSurface, u: f64, v: f64) -> Point3 {
        crate::surface_kernel::derivatives(surface, u, v, &crate::budget::Limits::default()).unwrap().point
    }

    #[test]
    fn a_revolved_prong_becomes_a_round_shaft_a_dome_and_a_flat_foot() {
        // 0.5 mm radius, 3 mm shaft, half a sphere on top.
        let mut profile = vec![(0.0, 0.0), (0.5, 0.0), (0.5, 3.0)];
        for step in 1..=8 {
            let angle = std::f64::consts::FRAC_PI_2 * step as f64 / 8.0;
            profile.push((if step == 8 { 0.0 } else { 0.5 * angle.cos() }, 3.0 + 0.5 * angle.sin()));
        }
        let mesh = crate::settings::revolve_profile(&profile, 48).unwrap();
        let faces = smooth_faces(&mesh).unwrap();
        assert_eq!(faces.len(), 5, "two halves of the shaft, two of the dome, one foot");
        for (surface, loops) in &faces {
            if !loops.is_empty() { continue; }
            for (u, v) in [(0.13, 0.27), (0.5, 0.51), (0.77, 0.9)] {
                let p = at(surface, u, v);
                let off = if p[2] <= 3.0 { p[0].hypot(p[1]) } else { p[0].hypot(p[1]).hypot(p[2] - 3.0) } - 0.5;
                assert!(off.abs() < 2.0e-4, "{p:?} is {off} off the prong");
            }
        }
    }

    #[test]
    fn a_coarse_prong_is_round_all_the_same() {
        let mut profile = vec![(0.0, 0.0), (0.4, 0.0), (0.38, 1.0)];
        for step in 1..=5 {
            let angle = std::f64::consts::FRAC_PI_2 * step as f64 / 5.0;
            profile.push((if step == 5 { 0.0 } else { 0.38 * angle.cos() }, 1.0 + 0.2 * angle.sin()));
        }
        for sides in [12, 16, 24] {
            let faces = smooth_faces(&crate::settings::revolve_profile(&profile, sides).unwrap()).unwrap();
            assert!(faces.len() <= 7, "{sides} sides became {} faces", faces.len());
        }
        let six = crate::settings::revolve_profile(&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)], 6).unwrap();
        assert_eq!(smooth_faces(&six).unwrap().len(), 8, "six sides are meant to be flat");
    }

    #[test]
    fn a_swept_ring_keeps_its_edges_and_a_block_its_six_sides() {
        let stations: Vec<_> = (0..96).map(|k| {
            let (sin, cos) = (std::f64::consts::TAU * k as f64 / 96.0).sin_cos();
            crate::settings::Station::new([3.0 * cos, 3.0 * sin, 0.0], [cos, sin, 0.0], [0.0, 0.0, 1.0]).unwrap()
        }).collect();
        let section = [(0.0, 0.0), (0.6, 0.0), (0.6, 1.0), (0.3, 1.2), (0.0, 1.0)];
        let mesh = crate::settings::sweep_section(&stations, &section, true).unwrap();
        let faces = smooth_faces(&mesh).unwrap();
        assert_eq!(faces.len(), 10);
        let block = crate::cutters::plane_cube::closed_box([0.0; 3], [1.0, 2.0, 3.0]).unwrap();
        assert_eq!(smooth_faces(&block).unwrap().len(), 6);
    }
}
