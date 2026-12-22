//! Smooth display normals within CAD faces; never changes the source geometry.
use crate::MeshData;
use std::collections::HashMap;

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| a[i] * b[i]).sum()
}
fn unit(n: [f32; 3]) -> [f32; 3] {
    let length = dot(n, n).sqrt();
    if length.is_finite() && length > 1e-20 {
        n.map(|v| v / length)
    } else {
        [0.; 3]
    }
}

/// Area weighted normals, split at source face boundaries and at sharp creases.
/// Only exactly coincident display vertices within a face share shading. Positions
/// are copied unchanged; duplicate seam vertices can share normals without welding
/// the CAD topology. The 45 degree guard also keeps temporary mesh Boolean edges sharp.
pub fn smooth_faces(positions: Vec<[f32; 3]>, triangles: &[([u32; 3], u32)]) -> MeshData {
    shade_faces(positions, triangles, &[])
}

/// [`smooth_faces`], but a vertex whose exact surface normal is known is shaded with it.
///
/// Long thin triangles, as on a bent tube, make averaged normals waver and a smooth surface
/// look blotched. `surface` holds a unit normal for each position; a zero one, or none past
/// its end, falls back to the triangles. The result has the same positions and triangles.
pub fn shade_faces(positions: Vec<[f32; 3]>, triangles: &[([u32; 3], u32)], surface: &[[f32; 3]]) -> MeshData {
    let exact = |i: u32| surface.get(i as usize).copied().unwrap_or([0.; 3]);
    let mut exacts = Vec::<[f32; 3]>::new();
    let mut groups: HashMap<([u32; 3], u32), u32> = HashMap::new();
    let mut directions = Vec::<[f32; 3]>::new();
    let mut next = Vec::<u32>::new();
    let mut mesh = MeshData::new(Vec::new(), Vec::with_capacity(triangles.len() * 3));
    for (triangle, face) in triangles {
        let p = triangle.map(|i| *positions.get(i as usize).expect("validated display triangle index"));
        let normal = cross(
            std::array::from_fn(|i| p[1][i] - p[0][i]),
            std::array::from_fn(|i| p[2][i] - p[0][i]),
        );
        let direction = unit(normal);
        for corner in 0..3 {
            let position = p[corner];
            let known = exact(triangle[corner]);
            let key = (
                position.map(|v| if v == 0. { 0 } else { v.to_bits() }),
                *face,
            );
            let head = groups.get(&key).copied().unwrap_or(u32::MAX);
            let mut index = head;
            while index != u32::MAX && !if known != [0.; 3] || exacts[index as usize] != [0.; 3] {
                // Both sides of a seam or of a crease keep their own surface normal.
                dot(exacts[index as usize], known) > 0.9998
            } else {
                dot(directions[index as usize], direction) >= std::f32::consts::FRAC_1_SQRT_2
                    || direction == [0.; 3]
                    || directions[index as usize] == [0.; 3]
            } {
                index = next[index as usize];
            }
            let index = if index != u32::MAX {
                index
            } else {
                let index = mesh.positions.len() as u32;
                mesh.positions.push(position);
                mesh.normals.push([0.; 3]);
                directions.push(direction);
                exacts.push(known);
                next.push(head);
                groups.insert(key, index);
                index
            };
            if directions[index as usize] == [0.; 3] {
                directions[index as usize] = direction;
            }
            for axis in 0..3 {
                mesh.normals[index as usize][axis] += normal[axis];
            }
            mesh.indices.push(index);
        }
    }
    for n in &mut mesh.normals {
        *n = unit(*n);
    }
    if !surface.is_empty() {
        let averaged = std::mem::take(&mut mesh.normals);
        mesh.normals = settle(&mesh.positions, &mesh.indices, &averaged, exacts);
    }
    mesh
}

/// The exact normals, except where the triangles are too coarse to carry them.
///
/// Along an edge of a smooth surface the normals of the two ends lean away from each other by
/// the same angle. A ripple finer than the triangles breaks that: its normal belongs to a spot
/// but would shade a whole long triangle, as a row of teeth. There the averaged normal, which
/// ignores the ripple, agrees better with the neighbours and is used instead.
fn settle(positions: &[[f32; 3]], indices: &[u32], averaged: &[[f32; 3]], mut exacts: Vec<[f32; 3]>) -> Vec<[f32; 3]> {
    for (exact, average) in exacts.iter_mut().zip(averaged) {
        if *exact == [0.; 3] { *exact = *average; }
    }
    // Below about 1 degree the difference does not show.
    const VISIBLE: f32 = 0.0175 * 0.0175;
    // Per vertex: disagreement of the exact and of the averaged normal, and the edges counted.
    let mut errors = vec![[0f32; 3]; exacts.len()];
    // A vertex beside a ripple is judged again once the ripple's own normals are replaced.
    for _ in 0..3 {
        errors.fill([0.; 3]);
        for triangle in indices.chunks_exact(3) {
            for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                let (a, b) = (triangle[a] as usize, triangle[b] as usize);
                let along = unit(std::array::from_fn(|k| positions[b][k] - positions[a][k]));
                for (one, other) in [(a, b), (b, a)] {
                    let lean = dot(exacts[other], along);
                    let error = &mut errors[one];
                    error[0] += (dot(exacts[one], along) + lean).powi(2);
                    error[1] += (dot(averaged[one], along) + lean).powi(2);
                    error[2] += 1.;
                }
            }
        }
        let mut changed = false;
        for ((exact, average), e) in exacts.iter_mut().zip(averaged).zip(&errors) {
            if e[0] > VISIBLE * e[2] && e[1] < 0.5 * e[0] {
                *exact = *average;
                changed = true;
            }
        }
        if !changed { break; }
    }
    exacts
}

/// Cofactor transform equals inverse transpose up to a common scale/sign. The
/// shader uses two-sided lighting, so mirrors are supported without dividing by a
/// potentially tiny determinant. A collapsed normal falls back to flat shading.
pub fn transform(normal: [f32; 3], model: [[f32; 4]; 4]) -> [f32; 3] {
    let x = model[0][..3].try_into().unwrap();
    let y = model[1][..3].try_into().unwrap();
    let z = model[2][..3].try_into().unwrap();
    let a = cross(y, z);
    let b = cross(z, x);
    let c = cross(x, y);
    unit(std::array::from_fn(|i| {
        a[i] * normal[0] + b[i] * normal[1] + c[i] * normal[2]
    }))
}
