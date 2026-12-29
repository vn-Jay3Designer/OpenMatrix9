// SPDX-License-Identifier: LGPL-2.1-or-later
//! Section, Intersection, Silhouette, Project and Pull found on the exact faces of the selected objects
//! ([`CurveFind`]). An add-on sees only their display meshes, whose sections are broken lines.
use super::*;
use om9_addon_abi::session::{CurveFind, FindWith, Geo};
use om9_core::geometry::{Point3, Transform};

impl Controller {
    /// What an add-on asked to find, as geometry in the world. `scale` is mm per add-on unit.
    pub(super) fn found_curves(&self, finds: &[CurveFind], scale: f64) -> Result<Vec<Geometry>> {
        let mut out = Vec::new();
        for find in finds {
            match self.found_on_faces(find, scale)? {
                Some(found) => out.extend(found),
                None => for geo in &find.instead {
                    out.push(super::addon_session::to_geometry(geo, scale)?.0);
                },
            }
        }
        // Two objects that touch in one point can name it more than once.
        let mut points: Vec<Point3> = Vec::new();
        out.retain(|geometry| match geometry {
            Geometry::Point(p) => {
                let new = !points.iter().any(|q| (0..3).all(|i| (p[i] - q[i]).abs() < 1e-6));
                if new { points.push(*p); }
                new
            }
            _ => true,
        });
        Ok(out)
    }

    #[cfg(not(feature = "occt-brep"))]
    fn found_on_faces(&self, _find: &CurveFind, _scale: f64) -> Result<Option<Vec<Geometry>>> { Ok(None) }

    /// None when an object of `find` has no exact faces.
    #[cfg(feature = "occt-brep")]
    fn found_on_faces(&self, find: &CurveFind, scale: f64) -> Result<Option<Vec<Geometry>>> {
        use om9_core::brep::BrepSourceAccess;
        use om9_kernel::object_curves::{self, Placed};
        let limits = self.coordinator.limits();
        let tolerance = self.document().effective_tolerance().map_or(1e-3, |t| t.absolute_mm);
        let failed = |e: om9_kernel::KernelError| Error::Io(e.to_string());
        let entity = |id: &str| self.selection.iter().find(|o| o.to_string() == id)
            .and_then(|o| self.document().entities.get(o))
            .ok_or(Error::Invalid("add-on result names an object that is not selected"));
        let object = entity(&find.id)?;
        let Some(body) = self.faces_of(object) else { return Ok(None) };
        let placed = Placed { source: body.source(), placement: object.placement };
        let found = match &find.with {
            FindWith::Plane { origin, normal } =>
                object_curves::section(placed, origin.map(|v| v * scale), *normal, limits).map_err(failed)?,
            FindWith::View => {
                let view = self.workspace.views.get(&self.workspace.active).ok_or(Error::Missing("active view"))?;
                let camera = &view.camera;
                let towards = std::array::from_fn(|i| camera.target[i] - camera.eye[i]);
                let perspective = matches!(camera.projection, om9_scene::camera::Projection::Perspective { .. });
                object_curves::silhouette(placed, camera.eye, towards, perspective, tolerance, limits).map_err(failed)?
            }
            FindWith::Object { id } => {
                let other = entity(id)?;
                if let Geometry::Curve(curve) = &other.geometry {
                    let curve = om9_core::top11::bake_curve(curve, other.placement)?;
                    return Ok(Some(crossings(&body, object.placement, &curve, limits)?));
                }
                let Some(second) = self.faces_of(other) else { return Ok(None) };
                object_curves::intersection(placed, Placed { source: second.source(), placement: other.placement }, limits)
                    .map_err(failed)?
            }
            FindWith::Projected { id, direction } => {
                let other = entity(id)?;
                let direction = *direction;
                let object_box = super::measure::world_bounds(self.document(), &[object.id])?;
                let curve = match &other.geometry {
                    Geometry::Curve(curve) => om9_core::top11::bake_curve(curve, other.placement)?,
                    Geometry::Point(p) => {
                        let p = other.placement.point(*p)?;
                        let reach = far(&object_box, &[p]);
                        let end = |s: f64| std::array::from_fn(|i| p[i] + direction[i] * reach * s);
                        let line = om9_core::geometry::Curve::Line { start: end(-1.0), end: end(1.0), domain: [0.0, 1.0] };
                        return Ok(Some(crossings(&body, object.placement, &line, limits)?));
                    }
                    _ => return Err(Error::Invalid("Select curves or points")),
                };
                let on_it = om9_core::curve_ops::sample_curve(&curve, 65, limits)?;
                object_curves::projection(placed, &curve, direction, far(&object_box, &on_it), limits).map_err(failed)?
            }
            FindWith::Pulled { id } => {
                let other = entity(id)?;
                match &other.geometry {
                    Geometry::Curve(curve) => object_curves::pull(placed,
                        &om9_core::top11::bake_curve(curve, other.placement)?, tolerance, limits),
                    Geometry::Point(p) => object_curves::closest(placed, other.placement.point(*p)?, limits),
                    _ => return Err(Error::Invalid("Select curves or points")),
                }.map_err(failed)?
            }
        };
        let curves = super::dup_border::join_ends(found.curves, tolerance, limits);
        Ok(Some(curves.into_iter().map(Geometry::Curve).chain(found.points.into_iter().map(Geometry::Point)).collect()))
    }

    /// The exact faces of an object, in its own frame: a surface, a solid, or a mesh that stands
    /// for a smooth body (heads, bezels). TSClay objects and plain meshes have none.
    #[cfg(feature = "occt-brep")]
    pub(super) fn faces_of(&self, entity: &om9_core::model::Entity) -> Option<om9_core::brep::Brep> {
        if om9_core::model::is_tspline_box_cage(entity) { return None; }
        match &entity.geometry {
            Geometry::Mesh(mesh) => self.mesh_as_solid(mesh).ok(),
            Geometry::Surface(_) | Geometry::Brep(_) | Geometry::NativeBrep(_) => self.exact_body(entity).ok(),
            _ => None,
        }
    }
}

/// The points where a curve in the world meets an object.
#[cfg(feature = "occt-brep")]
fn crossings(body: &om9_core::brep::Brep, placement: Transform, curve: &om9_core::geometry::Curve,
    limits: &om9_core::budget::Limits) -> Result<Vec<Geometry>> {
    let failed = |e: om9_kernel::KernelError| Error::Io(e.to_string());
    let world = om9_kernel::transform_ops::transform_brep(body, &placement, om9_kernel::creation::DEFAULT_DEFLECTION_MM, limits)
        .map_err(|e| Error::Io(e.to_string()))?;
    om9_kernel::intersect::curve_brep_fractions_including_endpoints(&world, curve, 1e-6, limits).map_err(failed)?
        .into_iter().map(|t| om9_core::curve_ops::point_at(curve, t, limits).map(Geometry::Point)).collect()
}

/// A length that passes a box from any of the points.
#[cfg(feature = "occt-brep")]
fn far(bounds: &om9_core::utilities::Bounds, from: &[Point3]) -> f64 {
    let mut low = bounds.min;
    let mut high = bounds.max;
    for p in from { for i in 0..3 { low[i] = low[i].min(p[i]); high[i] = high[i].max(p[i]); } }
    (0..3).map(|i| (high[i] - low[i]).powi(2)).sum::<f64>().sqrt() * 1.1 + 1.0
}
