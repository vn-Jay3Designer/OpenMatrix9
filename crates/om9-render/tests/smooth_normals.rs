use om9_render::{normals, shapes};

fn faces(indices: &[u32]) -> Vec<([u32; 3], u32)> {
    indices
        .chunks_exact(3)
        .map(|t| ([t[0], t[1], t[2]], 0))
        .collect()
}
#[test]
fn sphere_normals_follow_curvature_without_moving_display_triangles() {
    for (rings, segments) in [(16, 16), (64, 64)] {
        let input = shapes::sphere(rings, segments, 5.);
        let smooth = normals::smooth_faces(input.positions.clone(), &faces(&input.indices));
        assert_eq!(smooth.indices.len(), input.indices.len());
        for (before, after) in input.indices.iter().zip(&smooth.indices) {
            assert_eq!(
                input.positions[*before as usize],
                smooth.positions[*after as usize]
            );
        }
        for (p, n) in smooth.positions.iter().zip(&smooth.normals) {
            let length = n.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!(length.is_finite());
            // Degenerate pole triangles have zero area. Every used sphere vertex
            // also touches a non-degenerate triangle and receives a unit normal.
            assert!(length > 0.99, "{p:?}: {n:?}");
            let cosine = p.iter().zip(n).map(|(a, b)| a * b).sum::<f32>().abs() / 5.;
            assert!(
                cosine > 0.97,
                "normal deviates from radial direction: {p:?} {n:?}"
            );
        }
    }
}
#[test]
fn face_boundaries_and_sharp_temporary_mesh_edges_stay_sharp() {
    let positions = vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    for second_face in [0, 1] {
        let mesh = normals::smooth_faces(
            positions.clone(),
            &[([0, 1, 2], 0), ([0, 3, 1], second_face)],
        );
        assert_eq!(mesh.positions.len(), 6);
        assert_eq!(mesh.normals[mesh.indices[0] as usize], [0., 0., 1.]);
        assert_eq!(mesh.normals[mesh.indices[3] as usize], [0., 1., 0.]);
    }
}
#[test]
fn cofactor_normal_remains_perpendicular_under_scale_shear_and_mirror() {
    let model = [
        [2., 1., 0., 0.],
        [0., 3., 0.5, 0.],
        [0., 0., -4., 0.],
        [0., 0., 0., 1.],
    ];
    let normal = normals::transform([0., 0., 1.], model);
    for tangent in &model[..2] {
        let dot = (0..3).map(|i| normal[i] * tangent[i]).sum::<f32>();
        assert!(dot.abs() < 1e-6);
    }
}
/// A tube meshed the way OCCT does it: long thin triangles between uneven rows.
#[test]
fn exact_surface_normals_replace_the_averages_of_thin_triangles() {
    let radial = |i: usize| { let a = i as f32 * 0.2; [a.cos(), a.sin(), 0.] };
    let mut positions = Vec::new();
    let mut surface = Vec::new();
    for (row, z) in [0., 0.05, 9., 9.1].into_iter().enumerate() {
        for i in 0..8 {
            let n = radial(i);
            positions.push([n[0], n[1], z + (i * row % 3) as f32 * 0.3]);
            surface.push(n);
        }
    }
    let mut triangles = Vec::new();
    for row in 0..3u32 { for i in 0..7u32 {
        let a = row * 8 + i;
        triangles.push(([a, a + 1, a + 9], 0));
        triangles.push(([a, a + 9, a + 8], 0));
    } }
    let mesh = normals::shade_faces(positions.clone(), &triangles, &surface);
    assert_eq!(mesh.positions.len(), positions.len(), "one shaded vertex per surface point");
    for (corner, index) in mesh.indices.iter().enumerate() {
        let source = triangles[corner / 3].0[corner % 3] as usize;
        assert_eq!(mesh.positions[*index as usize], positions[source]);
        assert_eq!(mesh.normals[*index as usize], surface[source]);
    }
}
#[test]
fn a_seam_with_two_surface_normals_stays_split_and_unknown_normals_use_the_mesh() {
    let positions = vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 0.], [1., 0., 0.], [0., -1., 0.2]];
    let triangles = [([0, 1, 2], 0), ([3, 5, 4], 0)];
    let (a, b) = ([0., 0., 1.], [0., 0.195, 0.981]);
    let split = normals::shade_faces(positions.clone(), &triangles, &[a, a, a, b, b, b]);
    assert_eq!(split.positions.len(), 6);
    assert_eq!(split.normals[split.indices[3] as usize], b);
    let plain = normals::smooth_faces(positions.clone(), &triangles);
    let unknown = normals::shade_faces(positions, &triangles, &[[0.; 3]; 2]);
    assert_eq!((plain.positions, plain.normals, plain.indices), (unknown.positions, unknown.normals, unknown.indices));
}
/// A plate whose surface ripples by a few micrometres along one side, as dense splines do.
#[test]
fn a_ripple_finer_than_the_triangles_does_not_shade_them() {
    let (mut positions, mut surface, mut triangles) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..12u32 {
        let lean = if i % 2 == 0 { 0.12f32 } else { -0.05 };
        positions.extend([[i as f32 * 0.1, 0., 0.], [i as f32 * 0.1, 1., 0.]]);
        surface.extend([[0., 0., 1.], [0., lean, (1. - lean * lean).sqrt()]]);
        if i > 0 {
            let a = 2 * i - 2;
            triangles.extend([([a, a + 2, a + 1], 0), ([a + 1, a + 2, a + 3], 0)]);
        }
    }
    let mesh = normals::shade_faces(positions, &triangles, &surface);
    assert!(mesh.normals.iter().all(|n| n[2] > 0.9999), "{:?}", mesh.normals);
}
