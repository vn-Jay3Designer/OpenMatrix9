//! Round a mesh to the coordinates a binary STL can hold and mend what that rounding breaks.
//!
//! STL stores `f32`. A triangle thinner than one step of that grid has no area after rounding, or faces the
//! wrong way. Refusing the whole body for it is useless to the user, and dropping it opens a hole, so
//! `om9_core::mesh_mend` removes it: a closed mesh stays closed. A sliver it has to keep can be written
//! with a zero normal ([`crate::stl::StlOptions::keep_slivers`]), which readers accept.

use crate::stl::{StlError, TriangleSoup};
pub use om9_core::mesh_mend::Report as StlRepairReport;

/// `f32` steps (of the largest coordinate of a triangle) below which it counts as a sliver.
const GRID_STEPS: f64 = 2.0;

/// Round `soup` to `f32` and remove the triangles that collapse. `max_error` is the largest distance a
/// point may move by rounding; a farther one is [`StlError::Quantization`]. `check` is called regularly
/// so a caller can cancel, and `admit` before the table of touched triangles is allocated.
pub fn repair_for_stl(
    soup: &mut TriangleSoup,
    max_error: f64,
    mut check: impl FnMut() -> om9_core::Result<()>,
    admit: impl FnMut(u64) -> om9_core::Result<()>,
) -> om9_core::Result<StlRepairReport> {
    for (vertex, point) in soup.positions.iter_mut().enumerate() {
        if vertex % 1024 == 0 { check()?; }
        let rounded = point.map(|v| f64::from(v as f32) + 0.0);
        let moved = (rounded[0] - point[0]).hypot(rounded[1] - point[1]).hypot(rounded[2] - point[2]);
        // A coordinate that is not a number fails the comparison as well.
        if !(moved <= max_error) || rounded.iter().any(|v| !v.is_finite()) { return Err(StlError::Quantization { vertex }.into()); }
        *point = rounded;
    }
    let report = om9_core::mesh_mend::mend(&mut soup.positions, &mut soup.triangles, f64::from(f32::EPSILON) * GRID_STEPS, check, admit)?;
    if soup.triangles.is_empty() { return Err(StlError::Empty.into()); }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stl::{edge_topology, write_binary_stl_with_tolerance, StlOptions};

    fn repair(soup: &mut TriangleSoup) -> StlRepairReport {
        repair_for_stl(soup, 1e-3, || Ok(()), |_| Ok(())).unwrap()
    }
    fn volume(soup: &TriangleSoup) -> f64 {
        soup.triangles.iter().map(|t| { let [a, b, c] = t.map(|i| soup.positions[i as usize]); (a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0 }).sum()
    }
    fn cube() -> TriangleSoup {
        let positions = (0..8).map(|i| [f64::from(i & 1) * 10.0, f64::from(i >> 1 & 1) * 10.0, f64::from(i >> 2) * 10.0]).collect();
        let triangles = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]]
            .iter().flat_map(|q: &[u32; 4]| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
        TriangleSoup::new_f64(positions, triangles)
    }

    #[test]
    fn a_sound_mesh_is_only_rounded() {
        let mut soup = cube();
        assert_eq!(repair(&mut soup), StlRepairReport::default());
        assert_eq!(soup, cube());
    }

    #[test]
    fn a_vertex_almost_on_an_edge_does_not_open_the_cube() {
        // Split the edge 2-3 at a point a tenth of a nanometre off it on one side only: the flat triangle
        // (2, 3, 8) closes the gap.
        let mut soup = cube();
        soup.positions.push([4.0, 10.0 + 1e-10, 0.0]);
        let at = soup.triangles.iter().position(|t| (0..3).any(|i| t[i] == 2 && t[(i + 1) % 3] == 3)).unwrap();
        let third = soup.triangles[at].into_iter().find(|i| *i != 2 && *i != 3).unwrap();
        soup.triangles[at] = [2, 8, third];
        soup.triangles.push([8, 3, third]);
        soup.triangles.push([2, 3, 8]);
        assert_eq!(edge_topology(&soup).boundary, 0);
        let open = StlOptions { strict: false, ..Default::default() };
        assert!(write_binary_stl_with_tolerance(&soup, open, None).is_err(), "the sliver alone is refused");
        let report = repair(&mut soup);
        assert_eq!((report.flipped, report.kept), (1, 0));
        let topology = edge_topology(&soup);
        assert_eq!((topology.boundary, topology.non_manifold, topology.inconsistent_winding, topology.disconnected_vertices), (0, 0, 0, 0));
        assert!((volume(&soup) - 1000.0).abs() < 1e-3);
        write_binary_stl_with_tolerance(&soup, StlOptions::default(), Some(1e-3)).unwrap();
    }

    #[test]
    fn corners_that_round_together_are_merged() {
        // A pole whose fan starts from a ring of points a picometre apart.
        let n = 12u32;
        let ring = |r: f64, z: f64| (0..n).map(move |i| { let a = f64::from(i) / f64::from(n) * std::f64::consts::TAU; [r * a.cos(), r * a.sin(), z] });
        let mut positions: Vec<_> = ring(1e-12, 5.0).chain(ring(4.0, 0.0)).collect();
        positions.push([0.0, 0.0, 0.0]);
        let mut triangles = Vec::new();
        for i in 0..n {
            let j = (i + 1) % n;
            triangles.extend([[i, n + i, n + j], [i, n + j, j], [n + j, n + i, 2 * n]]);
            if i > 0 && i + 1 < n { triangles.push([0, i, i + 1]); }
        }
        let mut soup = TriangleSoup::new_f64(positions, triangles);
        assert_eq!(edge_topology(&soup).boundary, 0);
        let report = repair(&mut soup);
        assert_eq!(report.kept, 0);
        assert_eq!(soup.triangles.len(), 2 * n as usize, "a cone: one triangle a side, one a base sector");
        assert_eq!(edge_topology(&soup).boundary, 0);
        write_binary_stl_with_tolerance(&soup, StlOptions::default(), Some(1e-3)).unwrap();
    }

    #[test]
    fn a_flat_triangle_on_an_open_border_is_dropped() {
        let mut soup = TriangleSoup::new_f64(vec![[0., 0., 0.], [10., 0., 0.], [5., 5., 0.], [5., 0., 0.]],
            vec![[3, 1, 2], [0, 3, 2], [0, 1, 3]]);
        let report = repair(&mut soup);
        assert_eq!((report.removed, report.kept, soup.triangles.len()), (1, 0, 2));
    }

    #[test]
    fn a_point_that_moves_too_far_is_refused() {
        let mut soup = TriangleSoup::new_f64(vec![[100000.003, 0., 0.], [100001.003, 0., 0.], [100000.003, 1., 0.]], vec![[0, 1, 2]]);
        assert!(matches!(repair_for_stl(&mut soup, 1e-4, || Ok(()), |_| Ok(())), Err(om9_core::Error::Invalid(why)) if why.contains("too far from the origin")));
    }
}
