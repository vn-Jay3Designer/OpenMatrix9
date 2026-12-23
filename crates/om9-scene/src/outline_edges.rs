// SPDX-License-Identifier: LGPL-2.1-or-later
//! Mesh edges that can lie on the outline of a curved surface, as seen from somewhere.
use om9_core::geometry::Point3;
use std::collections::HashMap;

/// Two triangles closer to one plane than this (radians) never show an outline between them.
const FLAT: f64 = 1e-5;

/// Unit normal of a triangle, `None` when it has no area.
fn normal([a, b, c]: [Point3; 3]) -> Option<Point3> {
    let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
    let n = cross(u, v);
    let length = dot(n, n).sqrt();
    (length > 0. && length.is_finite()).then(|| n.map(|v| v / length))
}

fn dot(a: Point3, b: Point3) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn cross(a: Point3, b: Point3) -> Point3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// `[a, b, left, right]`: the vertices of each edge and the triangles on its two sides.
pub(crate) fn find(vertices: &[Point3], triangles: &[([u32; 3], u32)]) -> Vec<[u32; 4]> {
    // Weld by position: faces and seams may repeat a vertex.
    let span = vertices.iter().flatten().fold(1f64, |m, v| m.max(v.abs()));
    let quantum = span * 1e-7;
    let mut first = HashMap::with_capacity(vertices.len());
    let weld: Vec<u32> = vertices.iter().enumerate()
        .map(|(i, p)| *first.entry(p.map(|v| (v / quantum).round() as i64)).or_insert(i as u32)).collect();
    drop(first);
    let normals: Vec<Option<Point3>> = triangles.iter().map(|(t, _)| {
        let [Some(a), Some(b), Some(c)] = t.map(|i| vertices.get(i as usize).copied()) else { return None };
        normal([a, b, c])
    }).collect();
    let mut open: HashMap<(u32, u32), (u32, [u32; 2])> = HashMap::with_capacity(triangles.len());
    let mut edges = Vec::new();
    for (face, ([i, j, k], _)) in triangles.iter().enumerate() {
        if [i, j, k].iter().any(|i| **i as usize >= vertices.len()) { continue; }
        for [p, q] in [[*i, *j], [*j, *k], [*k, *i]] {
            let (a, b) = (weld[p as usize], weld[q as usize]);
            if a == b { continue; }
            let key = (a.min(b), a.max(b));
            let Some((other, [a, b])) = open.remove(&key) else {
                open.insert(key, (face as u32, [p, q]));
                continue;
            };
            let (Some(left), Some(right)) = (normals[other as usize], normals[face]) else { continue };
            let turn = cross(left, right);
            if dot(left, right) > 0. && dot(turn, turn) < FLAT * FLAT { continue; }
            edges.push([a, b, other, face as u32]);
        }
    }
    edges.shrink_to_fit();
    edges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_keeps_its_twelve_edges_and_no_diagonal() {
        let corner = |i: u32| [f64::from(i & 1), f64::from(i >> 1 & 1), f64::from(i >> 2)];
        let vertices: Vec<_> = (0..8).map(corner).collect();
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        // Every face has its own vertices, as solids do.
        let (mut own, mut triangles) = (Vec::new(), Vec::new());
        for (face, quad) in quads.iter().enumerate() {
            let base = own.len() as u32;
            own.extend(quad.map(|i: usize| vertices[i]));
            triangles.extend([([base, base + 1, base + 2], face as u32), ([base, base + 2, base + 3], face as u32)]);
        }
        let edges = find(&own, &triangles);
        assert_eq!(edges.len(), 12);
        for [a, b, left, right] in edges {
            let (a, b) = (own[a as usize], own[b as usize]);
            assert_eq!((0..3).filter(|&i| a[i] != b[i]).count(), 1, "{a:?} {b:?}");
            assert_ne!(triangles[left as usize].1, triangles[right as usize].1);
        }
    }

    #[test]
    fn a_cylinder_shows_its_two_side_lines_from_the_side() {
        use om9_core::{budget::Limits, geometry::Geometry, model::{Document, Entity}};
        use crate::scene::{RenderBuffers, Scene};
        let limits = Limits::default();
        let surface = om9_core::surface_kernel::cylinder([0.; 3], [1., 0., 0.], [0., 1., 0.], 5., 10., &limits).unwrap();
        let mut doc = Document::new("cylinder");
        let entity = Entity::new("cylinder", Geometry::Surface(surface), None);
        doc.entities.insert(entity.id, entity);
        let scene = Scene::capture(std::sync::Arc::new(doc), 1, &limits).unwrap();
        let buffers = &scene.objects[0].buffers;
        let RenderBuffers::Mesh { vertices, triangles, .. } = buffers.as_ref() else { panic!("mesh") };
        // Seen along y from the front, a little off the mesh lines.
        let view = [0.01, -1., 0.];
        let front = |face: u32| dot(normal(triangles[face as usize].0.map(|i| vertices[i as usize])).unwrap(), view) > 0.;
        let mut heights = [0.; 2];
        for &[a, b, left, right] in buffers.outline_edges() {
            if front(left) == front(right) { continue; }
            let (a, b) = (vertices[a as usize], vertices[b as usize]);
            assert!((a[0] - b[0]).abs() < 1e-6, "along the axis: {a:?} {b:?}");
            assert!(a[0].abs() > 4.9, "at the side: {a:?}");
            heights[usize::from(a[0] > 0.)] += (a[2] - b[2]).abs();
        }
        assert!(heights.iter().all(|h| (h - 10.).abs() < 1e-6), "both sides, whole: {heights:?}");
    }
}
