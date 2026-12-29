// SPDX-License-Identifier: LGPL-2.1-or-later
//! Pull Object to Rail (`OM9-L3-04-15-008`): the finger-rail morph placement.
//!
//! The sheet is sparse on this command ("morph setting parts onto the target rail"), so this
//! owner defines the smallest complete contract it can defend:
//!
//! * a rail is a circle (centre, axis, radius) — the finger rail ring the part must follow;
//! * a pull projects the part's origin onto that circle and returns the frame the part adopts;
//! * `Rigid` moves the shortest 3D vector, `Deform` keeps the part's height and only pulls it
//!   radially, which is the difference the rigid/deform option documents;
//! * every result carries the measured displacement, radial gap and axial offset so the UI and
//!   the evidence record do not have to guess.
use crate::{
    Error, Result,
    geometry::{Mesh, Point3},
    settings::{Frame, add, cross, dot, mul, norm, sub, unit},
};

/// The target rail: a circle around `axis` at `radius_mm` from `center`.
#[derive(Debug, Clone, PartialEq)]
pub struct Rail {
    pub center: Point3,
    /// Unit normal of the rail plane.
    pub axis: Point3,
    pub radius_mm: f64,
    /// Optional angular window in degrees (0 = +X direction); the sheet's rail start/end.
    pub range_deg: Option<[f64; 2]>,
}

impl Rail {
    pub fn new(center: Point3, axis: Point3, radius_mm: f64) -> Result<Self> {
        let axis = unit(axis)?;
        if !radius_mm.is_finite() || radius_mm <= 0.0 {
            return Err(Error::Invalid("rail radius"));
        }
        Ok(Self {
            center,
            axis,
            radius_mm,
            range_deg: None,
        })
    }

    pub fn with_range(mut self, from_deg: f64, to_deg: f64) -> Result<Self> {
        if !from_deg.is_finite() || !to_deg.is_finite() || from_deg >= to_deg {
            return Err(Error::Invalid("rail range"));
        }
        self.range_deg = Some([from_deg, to_deg]);
        Ok(self)
    }

    fn basis(&self) -> Result<(Point3, Point3)> {
        let hint = if self.axis[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let x = unit(sub(hint, mul(self.axis, dot(hint, self.axis))))?;
        let y = cross(self.axis, x);
        Ok((x, y))
    }

    /// Point on the rail at an angle measured from the rail's local +X axis.
    pub fn point_at_deg(&self, degrees: f64) -> Result<Point3> {
        let (x, y) = self.basis()?;
        let radians = degrees.to_radians();
        Ok(add(
            self.center,
            add(
                mul(x, self.radius_mm * radians.cos()),
                mul(y, self.radius_mm * radians.sin()),
            ),
        ))
    }
}

/// Where a point projects onto a rail.
#[derive(Debug, Clone, PartialEq)]
pub struct RailProjection {
    /// Nearest point on the rail circle.
    pub point: Point3,
    /// Radial distance of the input from the rail axis.
    pub radial_mm: f64,
    /// Position along the rail axis relative to its centre.
    pub axial_mm: f64,
    /// Angle around the rail axis in degrees, in the rail basis.
    pub angle_deg: f64,
}

impl Rail {
    /// Project a point onto the rail circle.
    pub fn project(&self, point: Point3) -> Result<RailProjection> {
        let relative = sub(point, self.center);
        let axial = dot(relative, self.axis);
        let radial = sub(relative, mul(self.axis, axial));
        let distance = norm(radial);
        if distance <= 1.0e-9 {
            return Err(Error::Invalid("rail projection on axis"));
        }
        let direction = unit(radial)?;
        let (x, y) = self.basis()?;
        let angle_deg = dot(direction, y).atan2(dot(direction, x)).to_degrees();
        if let Some([from, to]) = self.range_deg {
            let normalized = if angle_deg < from { angle_deg + 360.0 } else { angle_deg };
            if normalized < from || normalized > to {
                return Err(Error::Invalid("rail range"));
            }
        }
        Ok(RailProjection {
            point: add(self.center, mul(direction, self.radius_mm)),
            radial_mm: distance,
            axial_mm: axial,
            angle_deg,
        })
    }
}

/// How the part is moved onto the rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailPullMode {
    /// Shortest 3D translation onto the rail point.
    Rigid,
    /// Keep the part's axial position, pull it radially only.
    Deform,
    /// Stretch the part down until its foot follows the rail; its top stays (the Matrix way).
    Conform,
}

/// A completed pull.
#[derive(Debug, Clone, PartialEq)]
pub struct PullResult {
    pub origin: Point3,
    pub frame: Frame,
    pub displacement_mm: f64,
    /// Signed radial gap before the pull; 0 means the part already sat on the rail.
    pub radial_gap_mm: f64,
    /// Axial offset that `Rigid` removes and `Deform` keeps.
    pub axial_offset_mm: f64,
    pub angle_deg: f64,
}

impl PullResult {
    pub fn is_on_rail(&self, rail: &Rail, tolerance_mm: f64) -> bool {
        let relative = sub(self.origin, rail.center);
        let axial = dot(relative, rail.axis);
        let radial = norm(sub(relative, mul(rail.axis, axial)));
        (radial - rail.radius_mm).abs() <= tolerance_mm
    }
}

/// Pull one part origin (with a part axis) onto the rail.
pub fn pull_to_rail(
    origin: Point3,
    part_axis: Point3,
    rail: &Rail,
    mode: RailPullMode,
) -> Result<PullResult> {
    let projection = rail.project(origin)?;
    let relative = sub(origin, rail.center);
    let axial = dot(relative, rail.axis);
    let radial = sub(relative, mul(rail.axis, axial));
    let radial_direction = unit(radial)?;
    let (target, displacement) = match mode {
        RailPullMode::Rigid => {
            let target = projection.point;
            (target, norm(sub(target, origin)))
        }
        RailPullMode::Deform | RailPullMode::Conform => {
            let target = add(self_center(rail, axial), mul(radial_direction, rail.radius_mm));
            (target, (projection.radial_mm - rail.radius_mm).abs())
        }
    };
    let frame = Frame::from_axis(target, unit(part_axis)?, radial_direction)?;
    Ok(PullResult {
        origin: target,
        frame,
        displacement_mm: displacement,
        radial_gap_mm: projection.radial_mm - rail.radius_mm,
        axial_offset_mm: if mode == RailPullMode::Deform {
            projection.axial_mm
        } else {
            0.0
        },
        angle_deg: projection.angle_deg,
    })
}

fn self_center(rail: &Rail, axial: f64) -> Point3 {
    add(rail.center, mul(rail.axis, axial))
}

/// A report for a morphed mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshPullReport {
    pub mode: RailPullMode,
    pub vertices: usize,
    pub max_displacement_mm: f64,
    pub max_radial_error_mm: f64,
    pub axial_span_mm: f64,
}

/// Morph every vertex of a mesh onto the rail.
///
/// `Rigid` translates the whole body by one vector, so the shape is preserved exactly.
/// `Deform` sets each vertex's radial distance to the rail radius and keeps its axial
/// coordinate, which is the sheet's deform behaviour.
pub fn pull_mesh(mesh: &Mesh, rail: &Rail, mode: RailPullMode) -> Result<(Mesh, MeshPullReport)> {
    if mesh.vertices.is_empty() || mesh.faces.is_empty() {
        return Err(Error::Invalid("rail mesh"));
    }
    let mut out = mesh.clone();
    let mut max_displacement = 0.0_f64;
    let mut max_radial_error = 0.0_f64;
    let mut min_axial = f64::INFINITY;
    let mut max_axial = f64::NEG_INFINITY;
    match mode {
        RailPullMode::Rigid => {
            let centroid = mesh
                .vertices
                .iter()
                .fold([0.0; 3], |acc, point| add(acc, *point));
            let centroid = mul(centroid, 1.0 / mesh.vertices.len() as f64);
            let pull = pull_to_rail(centroid, [0.0, 0.0, 1.0], rail, mode)?;
            let delta = sub(pull.origin, centroid);
            max_displacement = norm(delta);
            for vertex in &mut out.vertices {
                *vertex = add(*vertex, delta);
            }
            max_radial_error = 0.0;
        }
        RailPullMode::Deform => {
            for vertex in &mut out.vertices {
                let relative = sub(*vertex, rail.center);
                let axial = dot(relative, rail.axis);
                let radial = sub(relative, mul(rail.axis, axial));
                let distance = norm(radial);
                if distance <= 1.0e-9 {
                    return Err(Error::Invalid("rail mesh on axis"));
                }
                let direction = unit(radial)?;
                let target = add(self_center(rail, axial), mul(direction, rail.radius_mm));
                max_displacement = max_displacement.max(norm(sub(target, *vertex)));
                max_radial_error = max_radial_error
                    .max((norm(sub(target, self_center(rail, axial))) - rail.radius_mm).abs());
                min_axial = min_axial.min(axial);
                max_axial = max_axial.max(axial);
                *vertex = target;
            }
        }
        RailPullMode::Conform => {
            out = pull_settings(std::slice::from_ref(mesh), rail, 1.0, 0.0)?.remove(0);
            for (from, to) in mesh.vertices.iter().zip(&out.vertices) {
                max_displacement = max_displacement.max(norm(sub(*to, *from)));
            }
        }
    }
    let axial_span = if min_axial.is_finite() && max_axial.is_finite() {
        max_axial - min_axial
    } else {
        0.0
    };
    Ok((
        out,
        MeshPullReport {
            mode,
            vertices: mesh.vertices.len(),
            max_displacement_mm: max_displacement,
            max_radial_error_mm: max_radial_error,
            axial_span_mm: axial_span,
        },
    ))
}

/// Stretch settings down to the rail: the lowest point of each setting lands on the rail circle
/// (plus `gap_mm`) and follows its curve, the top of the `zone` stays where it is, and everything
/// between moves in proportion. Bodies whose boxes touch are one setting, such as the prongs and
/// the rails of a head, and are stretched together.
pub fn pull_settings(
    bodies: &[Mesh],
    rail: &Rail,
    zone_fraction: f64,
    gap_mm: f64,
) -> Result<Vec<Mesh>> {
    if bodies.is_empty() || bodies.iter().any(|m| m.vertices.is_empty() || m.faces.is_empty()) {
        return Err(Error::Invalid("rail mesh"));
    }
    if !zone_fraction.is_finite() || !(0.05..=1.0).contains(&zone_fraction) {
        return Err(Error::Invalid("rail conform zone"));
    }
    if !gap_mm.is_finite() || !(-5.0..=5.0).contains(&gap_mm) {
        return Err(Error::Invalid("rail conform gap"));
    }
    let boxes: Vec<[Point3; 2]> = bodies.iter().map(|mesh| bounds(&mesh.vertices)).collect();
    let mut group: Vec<usize> = (0..bodies.len()).collect();
    for i in 0..bodies.len() {
        for j in 0..i {
            let touch = (0..3).all(|k| boxes[i][0][k] <= boxes[j][1][k] && boxes[j][0][k] <= boxes[i][1][k]);
            if touch && group[i] != group[j] {
                let (from, to) = (group[i], group[j]);
                for g in &mut group {
                    if *g == from { *g = to; }
                }
            }
        }
    }
    let radius = rail.radius_mm + gap_mm;
    if radius <= 0.0 {
        return Err(Error::Invalid("rail conform gap"));
    }
    let mut out = bodies.to_vec();
    for leader in 0..bodies.len() {
        let members: Vec<usize> = (0..bodies.len()).filter(|i| group[*i] == leader).collect();
        if members.is_empty() { continue; }
        let points: Vec<Point3> = members.iter().flat_map(|i| bodies[*i].vertices.iter().copied()).collect();
        let [low, high] = bounds(&points);
        let middle = sub(mul(add(low, high), 0.5), rail.center);
        let radial = sub(middle, mul(rail.axis, dot(middle, rail.axis)));
        if norm(radial) <= 1.0e-6 {
            return Err(Error::Invalid("rail mesh on axis"));
        }
        let mut up = unit(radial)?;
        // A setting that is only a little lopsided still stands straight up.
        for k in 0..3 {
            if up[k].abs() > 0.9994 && rail.axis[k].abs() < 1.0e-6 {
                let sign = up[k].signum();
                up = [0.0; 3];
                up[k] = sign;
            }
        }
        let side = cross(rail.axis, up);
        let height = |p: Point3| dot(sub(p, rail.center), up);
        let bottom = points.iter().map(|p| height(*p)).fold(f64::INFINITY, f64::min);
        let top = points.iter().map(|p| height(*p)).fold(f64::NEG_INFINITY, f64::max);
        let zone = (top - bottom) * zone_fraction;
        if zone <= 1.0e-9 {
            return Err(Error::Invalid("rail mesh is flat"));
        }
        for i in members {
            for vertex in &mut out[i].vertices {
                let raised = (height(*vertex) - bottom) / zone;
                if raised >= 1.0 { continue; }
                let across = dot(sub(*vertex, rail.center), side);
                if across.abs() >= radius * 0.98 {
                    return Err(Error::Invalid("setting is wider than the finger rail"));
                }
                let floor = (radius * radius - across * across).sqrt();
                *vertex = add(*vertex, mul(up, (floor - bottom) * (1.0 - raised)));
            }
            out[i].normals.clear();
        }
    }
    Ok(out)
}

fn bounds(points: &[Point3]) -> [Point3; 2] {
    points.iter().fold([[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]], |[low, high], p| {
        [std::array::from_fn(|k| low[k].min(p[k])), std::array::from_fn(|k| high[k].max(p[k]))]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::sphere;

    fn rail() -> Rail {
        Rail::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 10.0).unwrap()
    }

    #[test]
    fn a_rail_projects_a_point_radially() {
        let rail = rail();
        let projection = rail.project([14.0, 3.0, 2.5]).unwrap();
        assert!((projection.radial_mm - (14.0_f64 * 14.0 + 9.0).sqrt()).abs() < 1.0e-9);
        assert!((projection.point[2] - 0.0).abs() < 1.0e-9);
        assert!((projection.axial_mm - 2.5).abs() < 1.0e-9);
        assert!((norm(sub(projection.point, [0.0, 0.0, 0.0])) - 10.0).abs() < 1.0e-9);
    }

    #[test]
    fn a_rigid_pull_lands_on_the_rail_and_reports_the_move() {
        let rail = rail();
        let result = pull_to_rail([14.0, 0.0, 2.0], [0.0, 0.0, 1.0], &rail, RailPullMode::Rigid)
            .unwrap();
        assert!(result.is_on_rail(&rail, 1.0e-9));
        assert!((result.displacement_mm - 4.0_f64.hypot(2.0)).abs() < 1.0e-9);
        assert!((result.radial_gap_mm - 4.0).abs() < 1.0e-9);
    }

    #[test]
    fn a_deform_pull_keeps_the_axial_height() {
        let rail = rail();
        let result = pull_to_rail([14.0, 0.0, 2.0], [0.0, 0.0, 1.0], &rail, RailPullMode::Deform)
            .unwrap();
        assert!((result.origin[2] - 2.0).abs() < 1.0e-9);
        assert!((result.displacement_mm - 4.0).abs() < 1.0e-9);
        assert!(result.is_on_rail(&rail, 1.0e-9));
    }

    #[test]
    fn a_point_on_the_rail_axis_is_a_typed_refusal() {
        let rail = rail();
        assert_eq!(
            rail.project([0.0, 0.0, 5.0]).err(),
            Some(Error::Invalid("rail projection on axis"))
        );
    }

    #[test]
    fn a_range_excludes_a_pull_outside_the_window() {
        let rail = Rail::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 10.0)
            .unwrap()
            .with_range(0.0, 45.0)
            .unwrap();
        assert!(rail.project([10.0, 1.0, 0.0]).is_ok());
        assert_eq!(
            rail.project([-10.0, 0.0, 0.0]).err(),
            Some(Error::Invalid("rail range"))
        );
    }

    #[test]
    fn a_rigid_mesh_pull_preserves_the_shape() {
        let mesh = sphere([14.0, 0.0, 2.0], 2.0, 24).unwrap();
        let before = mesh.clone();
        let rail = rail();
        let (pulled, report) = pull_mesh(&mesh, &rail, RailPullMode::Rigid).unwrap();
        assert_eq!(pulled.vertices.len(), before.vertices.len());
        let delta = sub(pulled.vertices[0], before.vertices[0]);
        for (a, b) in pulled.vertices.iter().zip(&before.vertices) {
            assert!(norm(sub(sub(*a, *b), delta)) < 1.0e-9);
        }
        assert!(report.max_displacement_mm > 0.0);
    }

    #[test]
    fn a_deform_mesh_pull_puts_every_vertex_on_the_cylinder() {
        let mesh = sphere([14.0, 0.0, 2.0], 2.0, 24).unwrap();
        let rail = rail();
        let (pulled, report) = pull_mesh(&mesh, &rail, RailPullMode::Deform).unwrap();
        assert_eq!(pulled.vertices.len(), mesh.vertices.len());
        for vertex in &pulled.vertices {
            let relative = sub(*vertex, rail.center);
            let axial = dot(relative, rail.axis);
            let radial = norm(sub(relative, mul(rail.axis, axial)));
            assert!((radial - 10.0).abs() < 1.0e-9);
        }
        assert!(report.max_radial_error_mm < 1.0e-9);
        assert!(report.axial_span_mm > 0.0);
    }

    /// A block 4 x 4 x 6 standing on x = 11..17, as a prong and a wider rail beside it.
    #[test]
    fn a_head_is_stretched_to_the_rail_and_keeps_its_top() {
        let block = |x: [f64; 2], y: [f64; 2]| {
            let at = |i: usize| [x[i & 1], y[(i >> 1) & 1], if i & 4 == 0 { -1.0 } else { 1.0 }];
            Mesh {
                vertices: (0..8).map(at).collect(),
                faces: [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]]
                    .iter().map(|f| f.to_vec()).collect(),
                normals: Vec::new(), colors: Vec::new(), corner_uvs: Vec::new(),
            }
        };
        let bodies = [block([11.0, 17.0], [2.0, 3.0]), block([12.0, 14.0], [-3.0, 3.0]), block([11.0, 17.0], [-3.0, -2.0])];
        let out = pull_settings(&bodies, &rail(), 1.0, 0.0).unwrap();
        for (before, after) in bodies.iter().zip(&out) {
            for (a, b) in before.vertices.iter().zip(&after.vertices) {
                assert!((a[1] - b[1]).abs() < 1.0e-9 && (a[2] - b[2]).abs() < 1.0e-9);
                if a[0] == 17.0 { assert_eq!(a, b); }
                if a[0] == 11.0 { assert!((b[0].hypot(b[1]) - 10.0).abs() < 1.0e-9); }
                if a[0] == 14.0 { assert!(b[0] < 14.0 && b[0] > 13.0); }
            }
        }
        assert!(pull_settings(&[block([11.0, 17.0], [-10.5, 10.5])], &rail(), 1.0, 0.0).is_err());
    }
}
