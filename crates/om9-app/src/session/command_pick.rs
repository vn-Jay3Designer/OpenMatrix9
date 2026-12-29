// SPDX-License-Identifier: LGPL-2.1-or-later
//! Objects, faces, edges and points given to the running command by name instead of by a
//! pointer: what a click in a viewport does, for a script (MCP). Every step that takes a click
//! must be reachable here, so no command needs a hidden mouse step.
use super::*;
use om9_core::{geometry::Point3, identity::ObjectId};
use om9_scene::camera::Ray;
use om9_scene::scene::{RenderBuffers, Subelement};

/// The spot of an object nearest to a point: where a click there would land.
struct Spot {
    root: ObjectId,
    distance: f64,
    point: Point3,
    /// Unit normal of the display triangle; zero on a curve or point.
    normal: Point3,
    triangle: Option<usize>,
}

fn sub(a: Point3, b: Point3) -> Point3 { std::array::from_fn(|i| a[i] - b[i]) }
fn dot(a: Point3, b: Point3) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn along(a: Point3, d: Point3, t: f64) -> Point3 { std::array::from_fn(|i| a[i] + d[i] * t) }
fn cross(a: Point3, b: Point3) -> Point3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn on_segment(p: Point3, a: Point3, b: Point3) -> Point3 {
    let d = sub(b, a);
    along(a, d, (dot(sub(p, a), d) / dot(d, d).max(f64::MIN_POSITIVE)).clamp(0., 1.))
}

/// The point of triangle `t` nearest to `p`, with the triangle's unit normal.
fn on_triangle(p: Point3, t: [Point3; 3]) -> Option<(Point3, Point3)> {
    let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
    let length = dot(n, n).sqrt();
    if length <= f64::MIN_POSITIVE { return None; }
    let n = n.map(|v| v / length);
    let q = along(p, n, -dot(sub(p, t[0]), n));
    if (0..3).all(|i| dot(cross(sub(t[(i + 1) % 3], t[i]), sub(q, t[i])), n) >= 0.) { return Some((q, n)); }
    let d = |q: &Point3| dot(sub(p, *q), sub(p, *q));
    (0..3).map(|i| on_segment(p, t[i], t[(i + 1) % 3])).min_by(|a, b| d(a).total_cmp(&d(b))).map(|q| (q, n))
}

impl Spot {
    /// A line of sight that meets the object at this spot, whichever way the view looks.
    fn ray(&self) -> Ray {
        Ray { origin: along(self.point, self.normal, 0.05), direction: self.normal.map(|v| -v) }
    }
}

impl Controller {
    /// The spots nearest to `at` on the drawn objects, nearest first; only `root` when given.
    fn spots(&self, at: Point3, root: Option<ObjectId>) -> Result<Vec<Spot>> {
        let scene = self.scene().ok_or(Error::Missing("viewport scene"))?;
        let mut spots: Vec<Spot> = Vec::new();
        for object in &scene.objects {
            if !object.path.is_empty() || root.is_some_and(|root| root != object.root)
                || !object.selectable || !object.has_pick_geometry() { continue; }
            let placement = object.display_transform()?;
            let mut best: Option<Spot> = None;
            let mut offer = |point: Point3, normal: Point3, triangle: Option<usize>| {
                let distance = dot(sub(at, point), sub(at, point)).sqrt();
                if best.as_ref().is_none_or(|old| distance < old.distance) {
                    best = Some(Spot { root: object.root, distance, point, normal, triangle });
                }
            };
            match object.buffers.as_ref() {
                RenderBuffers::Points { points, .. } => {
                    for p in points { offer(placement.point(*p)?, [0.; 3], None); }
                }
                RenderBuffers::Curve { points, .. } => {
                    for pair in points.windows(2) {
                        offer(on_segment(at, placement.point(pair[0])?, placement.point(pair[1])?), [0.; 3], None);
                    }
                }
                RenderBuffers::Mesh { vertices, triangles, .. } => {
                    let mut world = Vec::new();
                    world.try_reserve_exact(vertices.len()).map_err(|_| Error::Budget("pick vertices"))?;
                    for v in vertices { world.push(placement.point(*v)?); }
                    for (index, (t, _)) in triangles.iter().enumerate() {
                        let corner = |i: usize| world.get(t[i] as usize).copied();
                        if let (Some(a), Some(b), Some(c)) = (corner(0), corner(1), corner(2))
                            && let Some((point, normal)) = on_triangle(at, [a, b, c]) {
                            offer(point, normal, Some(index));
                        }
                    }
                }
            }
            spots.extend(best);
        }
        spots.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        Ok(spots)
    }

    /// The face under a spot of a solid, with the display triangle that proves it; without a
    /// point, the middle of the largest triangle of `face`.
    #[cfg(feature = "occt-brep")]
    #[allow(clippy::type_complexity)]
    fn brep_face_at(&self, root: ObjectId, at: Option<Point3>, face: Option<uuid::Uuid>)
        -> Result<Option<(uuid::Uuid, ([Point3; 3], f64), Ray)>> {
        let scene = self.scene().ok_or(Error::Missing("viewport scene"))?;
        let Some(entity) = self.document().entities.get(&root) else { return Err(Error::Stale("picked object")) };
        if !matches!(entity.geometry, Geometry::Brep(_)) { return Ok(None); }
        let display = scene.root_brep_pick_display(&self.document().stamp(root)?)?;
        let mut best: Option<(f64, uuid::Uuid, [Point3; 3], Spot)> = None;
        for t in &display.triangles {
            let Some(id) = display.topology.faces.get(t[3] as usize).copied() else { continue };
            if face.is_some_and(|face| face != id) { continue; }
            let corner = |i: usize| display.points.get(t[i] as usize).copied().ok_or(Error::Stale("face display"));
            let local = [corner(0)?, corner(1)?, corner(2)?];
            let mut world = local;
            for p in &mut world { *p = entity.placement.point(*p)?; }
            let n = cross(sub(world[1], world[0]), sub(world[2], world[0]));
            let centre = std::array::from_fn(|i| (world[0][i] + world[1][i] + world[2][i]) / 3.);
            let Some((point, normal)) = on_triangle(at.unwrap_or(centre), world) else { continue };
            let score = match at { Some(at) => dot(sub(at, point), sub(at, point)), None => -dot(n, n) };
            if best.as_ref().is_none_or(|(old, ..)| score < *old) {
                best = Some((score, id, local, Spot { root, distance: 0., point, normal, triangle: None }));
            }
        }
        Ok(best.map(|(_, id, local, spot)| (id, (local, display.deflection_mm), spot.ray())))
    }

    /// Objects taken by a selection box while a command of OM9 itself waits for objects: each is
    /// given to the step, as if clicked in turn, until the command goes on to another step.
    /// None when nothing is waiting for an object.
    pub fn command_pick_many(&mut self, ids: &[ObjectId], remove: bool) -> Option<Result<()>> {
        let step = |c: &Self| c.prompt().chars().filter(|x| !x.is_ascii_digit()).collect::<String>();
        let start = step(self);
        let mut taken = 0;
        let mut refused = None;
        for id in ids {
            match self.command_pick(*id, None, None, remove) {
                None if taken == 0 && refused.is_none() => return None,
                None => break,
                Some(Ok(())) => taken += 1,
                Some(Err(error)) => refused = Some(error),
            }
            if step(self) != start { break; }
        }
        if ids.is_empty() { return None; }
        Some(match refused { Some(error) if taken == 0 => Err(error), _ => Ok(()) })
    }

    /// Gives `id` (or one of its faces or edges) to the running command as a click on it does.
    /// `at` is where the click lands; `remove` is the click with Ctrl. None when no command of
    /// OM9 itself is waiting for an object: then the pick is an ordinary selection.
    pub(crate) fn command_pick(&mut self, id: ObjectId, subset: Option<&Subelement>, at: Option<Point3>, remove: bool)
        -> Option<Result<()>> {
        if let Some(result) = self.gem_command_pick(id, subset, at) { return Some(result); }
        if !self.is_running() && self.addon_picks_face() {
            // A step that also takes whole objects: only a solid needs to be told which face.
            let whole = self.addon_collects_objects() && subset.is_none() && at.is_none()
                && !matches!(self.document().entities.get(&id).map(|e| &e.geometry), Some(Geometry::Brep(b)) if b.topology().faces.len() > 1);
            if remove || whole { return None; }
            return Some(self.face_command_pick(id, subset, at));
        }
        if !self.is_running() || self.isolating_objects() { return None; }
        let part = |c: &Self| subset.map(|subset| c.root_subobject(id, subset.clone())).transpose();
        if self.dupedge_needs_pick() {
            return Some(match part(self) {
                Ok(Some(edge)) => self.dupedge_pick(edge),
                Ok(None) => Err(Error::Missing("give the edge: an object alone has several (subobjects, kind brep_edge)")),
                Err(error) => Err(error),
            });
        }
        if self.solid_slab_needs_curve() { return Some(self.solid_slab_pick_curve(id)); }
        if matches!(self.solid_sphere_brep_edge_stage(), 1 | 2) {
            return Some(match part(self) {
                Ok(Some(edge)) => match (at, self.solid_sphere_brep_edge_stage()) {
                    (None, 2) => Err(Error::Missing("give the center on the edge as a point")),
                    (at, _) => self.solid_sphere_pick_brep_edge(edge, at.unwrap_or_default()),
                },
                Ok(None) => self.solid_sphere_pick_curve(id),
                Err(error) => Err(error),
            });
        }
        if self.solid_fillet_needs_edge() {
            return Some(part(self).and_then(|edge| self.solid_fillet_pick_edge(
                edge.ok_or(Error::Missing("give the edges to fillet (subobjects, kind brep_edge)"))?)));
        }
        if self.solid_face_needs_pick() {
            return Some(part(self).and_then(|face| {
                let face = face.ok_or(Error::Missing("give the faces (subobjects, kind brep_face)"))?;
                if remove { self.solid_extract_remove_face(face) } else { self.solid_extract_pick_face(face) }
            }));
        }
        if self.solid_pipe_needs_curve() {
            return Some(match part(self) {
                Ok(Some(edge)) if self.solid_pipe_chain_selecting() => self.solid_pipe_pick_edge(edge),
                Ok(_) => self.solid_pipe_pick_curve(id),
                Err(error) => Err(error),
            });
        }
        if self.solid_boolean_needs_object() { return Some(self.solid_boolean_pick(id, remove)); }
        if self.top11_needs_object() {
            return Some(if remove { self.top11_remove_object(id) } else { self.top11_accept_object(id) }.map(|_| ()));
        }
        let iso = self.top11_split_iso_target().is_some();
        if iso || self.top11_trim_many_ready() {
            return Some((|| {
                let at = at.ok_or(Error::Missing("give the point of the object to pick (`at`): the part there is taken"))?;
                let spot = self.spots(at, Some(id))?.into_iter().next().ok_or(Error::Missing("picked object"))?;
                let ray = if spot.triangle.is_some() { spot.ray() } else {
                    let (origin, direction) = self.view_ray_through(spot.point).ok_or(Error::Missing("active viewport"))?;
                    Ray { origin, direction }
                };
                if iso { self.top11_split_iso_accept_viewport_pick(id, spot.point, ray) }
                else { self.top11_trim_many_accept_viewport_pick(id, spot.point, ray).map(|_| ()) }
            })());
        }
        None
    }

    /// An add-on step that takes a click on a face (Move Face): the object and the point of it.
    fn face_command_pick(&mut self, id: ObjectId, subset: Option<&Subelement>, at: Option<Point3>) -> Result<()> {
        #[cfg(feature = "occt-brep")]
        let on_face = {
            let face = match subset { Some(Subelement::BrepFace(face)) => Some(*face), _ => None };
            if face.is_none() && at.is_none() { return Err(Error::Missing("give the face (subobjects, kind brep_face) or a point on it")); }
            self.brep_face_at(id, at, face)?.map(|(_, _, ray)| along(ray.origin, ray.direction, 0.05))
        };
        #[cfg(not(feature = "occt-brep"))]
        let on_face: Option<Point3> = { let _ = subset; None };
        let point = match (on_face, at) {
            (Some(point), _) => point,
            (None, Some(at)) => self.spots(at, Some(id))?.first().map(|spot| spot.point).ok_or(Error::Missing("picked object"))?,
            (None, None) => return Err(Error::Missing("give a point on the face")),
        };
        self.addon_pick_face(id, point)
    }

    /// The gem, setting and cutter steps that wait for an object.
    fn gem_command_pick(&mut self, id: ObjectId, subset: Option<&Subelement>, at: Option<Point3>) -> Option<Result<()>> {
        use super::gem::GemTool;
        match self.gem_needs_viewport_pick() {
            Some(GemTool::Custom) => return Some(self.gem_custom_pick_curve(id)),
            Some(GemTool::Positioner) => return Some(self.gem_positioner_pick_gem(id)),
            _ => {}
        }
        if let Some(session) = self.gem_cluster_session() {
            if session.layout_pick {
                let center = session.tool.uses_center();
                return Some(if center { self.gem_cluster_pick_center(id) } else { self.gem_cluster_pick_curve(id) });
            }
            if session.orient_pick.is_some() { return Some(self.gem_orient_pick_object(id)); }
        }
        if let Some(pick) = self.gem_builder_pick() {
            use super::gem_placement::GemBuilderPick;
            if pick == GemBuilderPick::SplopCenter { return None; }
            #[cfg(feature = "occt-brep")]
            if matches!(pick, GemBuilderPick::Surface | GemBuilderPick::SplopSurface) {
                let mut face = match subset { Some(Subelement::BrepFace(face)) => Some(*face), _ => None };
                // A solid named as a whole: its only face, or for stones any face, because every
                // stone then goes to the face under its own point.
                if face.is_none() && at.is_none()
                    && let Some(Geometry::Brep(brep)) = self.document().entities.get(&id).map(|entity| &entity.geometry) {
                    let faces = &brep.topology().faces;
                    if faces.len() == 1 || pick == GemBuilderPick::Surface { face = faces.first().copied(); }
                    else { return Some(Err(Error::Missing("give the face (subobjects, kind brep_face) or a point on it (`at`)"))); }
                }
                if face.is_some() || at.is_some() {
                    match self.brep_face_at(id, at, face) {
                        Ok(Some((face, witness, ray))) => return Some(self.gem_placement_pick_brep_face(id, face, witness, ray)),
                        Ok(None) => {}
                        Err(error) => return Some(Err(error)),
                    }
                }
            }
            return Some(self.gem_placement_pick_target(id));
        }
        if self.gem_edits_session().is_some_and(|session| session.control_pick.is_some()) {
            return Some(self.gem_control_pick_object(id));
        }
        if self.gem_style_needs_pick() { return Some(self.gem_style_pick_gem(id)); }
        if self.gem_match_needs_pick() { return Some(self.gem_match_pick_gem(id)); }
        // With stones chosen a cutter still takes more of them; any other object is selected.
        let more = self.gem_cutter_session().is_some_and(|s| s.pick_gems && !s.stones.is_empty())
            || self.row_cutter_session().is_some_and(|s| s.pick_gems && !s.stones.is_empty());
        if more && om9_core::gem::gem_record_in(self.document(), id).is_none() { return None; }
        if self.gem_cutter_needs_pick() { return Some(self.gem_cutter_pick_object(id)); }
        if self.row_cutter_needs_pick() { return Some(self.row_cutter_pick_object(id)); }
        if self.bezel_cutter_needs_pick() { return Some(self.bezel_cutter_pick_object(id)); }
        if self.ring_cutter_needs_pick() { return Some(self.ring_cutter_pick_object(id)); }
        if self.bead_model_needs_pick() { return Some(self.bead_pick_model(id)); }
        if self.prong_needs_pick() { return Some(self.prong_pick_object(id)); }
        if self.gem_pave_needs_surface() { return Some(self.gem_pave_pick_surface(id)); }
        if self.gem_springs_needs_gems() { return Some(self.gem_springs_pick_gem(id)); }
        None
    }

    /// A point given to a step that takes clicks on a surface (stones, prongs and beads on a
    /// surface): it goes to the nearest spot of that surface, on whichever side it lies. None
    /// when the running step takes ordinary points.
    pub(crate) fn command_surface_point(&mut self, at: Point3) -> Option<Result<()>> {
        if !self.is_running() && self.addon_picks_face() {
            return Some(self.spots(at, None).and_then(|spots| {
                let spot = spots.into_iter().find(|spot| spot.triangle.is_some()).ok_or(Error::Missing("a face near the point"))?;
                self.face_command_pick(spot.root, None, Some(spot.point))
            }));
        }
        if self.gem_pave_needs_start_point() { return Some(self.gem_pave_pick_start_point(at)); }
        let stones = self.gem_surface_manual();
        let splop = self.gem_splop_manual();
        let prong = self.prong_surface_ready();
        if !(stones || splop || prong || self.bead_surface_ready()) { return None; }
        let bound = if stones || splop {
            self.gem_placement_session().and_then(|session| session.surface_source_id())
        } else { None };
        Some((|| {
            let mut refused = Error::Missing("a surface near the point");
            let spots = self.spots(at, bound)?;
            for spot in spots.into_iter().filter(|spot| spot.triangle.is_some()).take(8) {
                #[allow(unused_mut)]
                let mut ray = spot.ray();
                #[cfg(feature = "occt-brep")]
                if stones && let Some((face, witness, on_face)) = self.brep_face_at(spot.root, Some(at), None)? {
                    self.gem_surface_follow_face(spot.root, face, witness)?;
                    ray = on_face;
                }
                let result = if stones { self.gem_surface_click(ray, None) }
                    else if splop { self.gem_splop_click(ray) }
                    else if prong { self.prong_surface_click(ray) }
                    else { self.bead_surface_pointer(ray, true) };
                match result { Ok(()) => return Ok(()), Err(error) => refused = error }
            }
            Err(refused)
        })())
    }
}
