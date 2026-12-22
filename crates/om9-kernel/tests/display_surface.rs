// SPDX-License-Identifier: LGPL-2.1-or-later
//! What a solid shows beside its triangles: isocurves that end at the trims of their face, and
//! shading normals of its exact surfaces.
use om9_core::{
    brep::Brep,
    budget::Limits,
    geometry::{Curve, NurbsCurve, NurbsSurface},
};
use om9_kernel::{
    creation::{self, DEFAULT_DEFLECTION_MM, Primitive},
    display_normals::display_normals,
    editing::default_face_isocurves_from_source_admitted,
};

fn limits() -> Limits {
    Limits::default()
}

/// A straight line of any degree, as Rhino files often store the trims of a facet.
fn line(a: [f64; 2], b: [f64; 2], degree: usize) -> NurbsCurve {
    let at = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, 0.];
    NurbsCurve {
        degree,
        poles: (0..=degree).map(|i| at(i as f64 / degree as f64)).collect(),
        weights: vec![1.; degree + 1],
        knots: [vec![0.; degree + 1], vec![1.; degree + 1]].concat(),
        domain: [0., 1.],
        periodic: false,
        reversed: false,
        seam: None,
    }
}

fn polygon(corners: &[[f64; 2]], degree: usize) -> Vec<NurbsCurve> {
    (0..corners.len()).map(|i| line(corners[i], corners[(i + 1) % corners.len()], degree)).collect()
}

/// A flat square sheet from (−10, −10) to (10, 10), much larger than the faces cut from it.
fn sheet() -> NurbsSurface { sheet_over([-10., -10.], [10., 10.]) }

fn sheet_over(a: [f64; 2], b: [f64; 2]) -> NurbsSurface {
    NurbsSurface {
        degree: [1, 1],
        size: [2, 2],
        poles: vec![[a[0], a[1], 0.], [a[0], b[1], 0.], [b[0], a[1], 0.], [b[0], b[1], 0.]],
        weights: vec![1.; 4],
        knots: [vec![0., 0., 1., 1.], vec![0., 0., 1., 1.]],
        domain: [[0., 1.], [0., 1.]],
        periodic: [false, false],
        reversed: false,
    }
}

/// Ends of the straight isocurves of a flat face.
fn isocurves(surface: &NurbsSurface, loops: &[Vec<NurbsCurve>]) -> Vec<[[f64; 2]; 2]> {
    let face = creation::trimmed_face(surface, loops, DEFAULT_DEFLECTION_MM, &limits()).expect("face");
    default_face_isocurves_from_source_admitted(face.source(), &limits(), |_, _| Ok(()))
        .expect("isocurves")
        .iter()
        .map(|curve| {
            let (a, b) = match curve {
                Curve::Line { start, end, .. } => (*start, *end),
                Curve::Nurbs(curve) => (curve.poles[0], *curve.poles.last().unwrap()),
                other => panic!("isocurve of a plane: {other:?}"),
            };
            [[a[0], a[1]], [b[0], b[1]]]
        })
        .collect()
}

/// Distance outside a convex polygon with counter-clockwise corners.
fn outside(corners: &[[f64; 2]], p: [f64; 2]) -> f64 {
    (0..corners.len())
        .map(|i| {
            let (a, b) = (corners[i], corners[(i + 1) % corners.len()]);
            let d = [b[0] - a[0], b[1] - a[1]];
            (d[1] * (p[0] - a[0]) - d[0] * (p[1] - a[1])) / d[0].hypot(d[1])
        })
        .fold(f64::MIN, f64::max)
}

#[test]
fn isocurves_of_gem_facets_run_from_trim_to_trim() {
    let facets: [&[[f64; 2]]; 4] = [
        // Star, kite, girdle facet and table of a brilliant cut, turned at odd angles.
        &[[0.1, 0.2], [3.3, 1.1], [1.2, 2.9]],
        &[[0., 0.], [1.7, -2.3], [4.1, -0.4], [2.2, 2.6]],
        &[[-4., 1.], [2.5, 0.9], [2.6, 1.3], [-3.9, 1.6]],
        &[[3., 0.], [2., 2.2], [0., 3.], [-2.1, 2.], [-3., 0.], [-2., -2.1], [0., -3.], [2.2, -2.]],
    ];
    for corners in facets {
        for degree in [1, 3] {
            for turn in 0..12 {
                let (sin, cos) = (turn as f64 * 0.37).sin_cos();
                let corners: Vec<_> = corners.iter().map(|p| [p[0] * cos - p[1] * sin, p[0] * sin + p[1] * cos]).collect();
                // Rhino files often carry surfaces shrunk to the extent of the facet.
                let edge = |k: usize, pick: fn(f64, f64) -> f64| corners.iter().map(|p| p[k]).reduce(pick).unwrap();
                let shrunk = sheet_over([edge(0, f64::min), edge(1, f64::min)], [edge(0, f64::max), edge(1, f64::max)]);
                for surface in [sheet(), shrunk] {
                    let wires = isocurves(&surface, &[polygon(&corners, degree)]);
                    assert_eq!(wires.len(), 2, "one isocurve each way: {corners:?} degree {degree}");
                    for end in wires.iter().flatten() {
                        let gap = outside(&corners, *end);
                        assert!(gap.abs() < 1e-5, "isocurve ends {gap} mm from the trim: {corners:?} degree {degree}");
                    }
                }
            }
        }
    }
}

#[test]
fn an_untrimmed_face_keeps_whole_isocurves() {
    let wires = isocurves(&sheet(), &[]);
    assert_eq!(wires.len(), 2);
    for [a, b] in wires { assert!(((a[0] - b[0]).hypot(a[1] - b[1]) - 20.).abs() < 1e-9); }
}

#[test]
fn isocurves_stop_at_a_hole() {
    let square = polygon(&[[-4., -4.], [4., -4.], [4., 4.], [-4., 4.]], 1);
    let hole = polygon(&[[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]], 3);
    let mut turned = hole.clone();
    turned.reverse();
    for curve in &mut turned { curve.poles.reverse(); }
    for hole in [hole, turned] {
        let wires = isocurves(&sheet(), &[square.clone(), hole]);
        assert_eq!(wires.len(), 4, "{wires:?}");
        for [a, b] in wires {
            assert!(((a[0] - b[0]).hypot(a[1] - b[1]) - 3.).abs() < 1e-5, "{a:?} {b:?}");
        }
    }
}

/// Display points of the triangles with their normals; the points of edge lines have none.
fn shaded(brep: &Brep) -> Vec<([f64; 3], [f32; 3])> {
    let display = brep.display();
    let normals = display_normals(brep.source(), display, || Ok(())).expect("normals");
    assert_eq!(normals.len(), display.points.len());
    let used: std::collections::BTreeSet<u32> = display.triangles.iter().flat_map(|t| t[..3].to_vec()).collect();
    used.into_iter().map(|i| (display.points[i as usize], normals[i as usize])).collect()
}

/// Largest angle in degrees between the surface normals and `exact`, over the display points.
fn worst(brep: &Brep, exact: impl Fn([f64; 3]) -> [f64; 3]) -> f64 {
    shaded(brep).iter().map(|(p, n)| {
        let e = exact(*p);
        let length = e.iter().map(|x| x * x).sum::<f64>().sqrt();
        let dot: f64 = (0..3).map(|k| e[k] / length * f64::from(n[k])).sum();
        dot.clamp(-1., 1.).acos().to_degrees()
    }).fold(0., f64::max)
}

#[test]
fn round_solids_get_the_normals_of_their_surfaces() {
    let sphere = creation::primitive(Primitive::Sphere { radius_mm: 3. }, DEFAULT_DEFLECTION_MM, &limits()).unwrap();
    assert!(worst(&sphere, |p| p) < 0.1);
    let torus = creation::primitive(Primitive::Torus { ring_radius_mm: 9., tube_radius_mm: 1.5 }, DEFAULT_DEFLECTION_MM, &limits()).unwrap();
    assert!(worst(&torus, |p| {
        let ring = 9. / p[0].hypot(p[1]);
        [p[0] - p[0] * ring, p[1] - p[1] * ring, p[2]]
    }) < 0.1);
}

/// Half a torus as a spline surface, the way a swept ring arrives from a file.
fn spline_tube() -> NurbsSurface {
    let w = std::f64::consts::FRAC_1_SQRT_2;
    let square = [(1., 0.), (1., 1.), (0., 1.), (-1., 1.), (-1., 0.), (-1., -1.), (0., -1.), (1., -1.), (1., 0.)];
    let (mut poles, mut weights) = (Vec::new(), Vec::new());
    for (i, (cx, cy)) in square[..5].iter().enumerate() {
        for (j, (r, z)) in square.iter().enumerate() {
            let radius = 9. + 1.5 * r;
            poles.push([radius * cx, radius * cy, 1.5 * z]);
            weights.push((if i % 2 == 1 { w } else { 1. }) * if j % 2 == 1 { w } else { 1. });
        }
    }
    NurbsSurface {
        degree: [2, 2],
        size: [5, 9],
        poles,
        weights,
        knots: [vec![0., 0., 0., 0.5, 0.5, 1., 1., 1.], vec![0., 0., 0., 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1., 1., 1.]],
        domain: [[0., 1.], [0., 1.]],
        periodic: [false, false],
        reversed: false,
    }
}

#[test]
fn a_bent_spline_tube_is_shaded_by_its_surface() {
    let tube = creation::trimmed_face(&spline_tube(), &[], DEFAULT_DEFLECTION_MM, &limits()).unwrap();
    // The side is the one the triangles show, so compare without the sign.
    let exact = |p: [f64; 3]| {
        let ring = 9. / p[0].hypot(p[1]);
        [p[0] - p[0] * ring, p[1] - p[1] * ring, p[2]]
    };
    let (out, back) = (worst(&tube, exact), worst(&tube, |p| exact(p).map(|x| -x)));
    assert!(out.min(back) < 0.1, "{out} {back}");
}

#[test]
fn a_crease_inside_a_surface_is_left_to_the_mesh() {
    // A roof: one spline surface of degree 1 that bends by 90° along x = 0.
    let roof = NurbsSurface {
        degree: [1, 1],
        size: [3, 2],
        poles: vec![[-2., 0., 0.], [-2., 5., 0.], [0., 0., 2.], [0., 5., 2.], [2., 0., 0.], [2., 5., 0.]],
        weights: vec![1.; 6],
        knots: [vec![0., 0., 0.5, 1., 1.], vec![0., 0., 1., 1.]],
        domain: [[0., 1.], [0., 1.]],
        periodic: [false, false],
        reversed: false,
    };
    let face = creation::trimmed_face(&roof, &[], DEFAULT_DEFLECTION_MM, &limits()).unwrap();
    for (p, n) in shaded(&face) {
        if p[0].abs() <= 1e-7 {
            assert_eq!(n, [0.; 3], "{p:?}");
        } else if p[0].abs() > 1e-3 {
            assert!((n[0].abs() - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4, "{p:?} {n:?}");
            assert!((f64::from(n[0] * n[2]) * p[0]) > 0., "{p:?} {n:?}");
        }
    }
}

#[test]
fn cancel_stops_the_normals() {
    let sphere = creation::primitive(Primitive::Sphere { radius_mm: 3. }, DEFAULT_DEFLECTION_MM, &limits()).unwrap();
    let result = display_normals(sphere.source(), sphere.display(), || Err(om9_core::Error::Canceled));
    assert!(matches!(result, Err(om9_core::Error::Canceled)));
}
