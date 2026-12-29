// SPDX-License-Identifier: LGPL-2.1-or-later
//! Settings, prongs, bezels, beads and cutters are kept as closed meshes, because their panels
//! rebuild them. A Boolean needs exact solids: this gives such a body its smooth solid form at
//! the moment the Boolean runs, as part of the same Undo step.
use super::*;
use om9_core::{geometry::Mesh, transaction::SOLID_FORM_LABEL};
use om9_kernel::editing::{self, BooleanOutcome};

/// The separate bodies one mesh may hold (the prongs of a halo are one object).
const MAX_BODIES: usize = 96;
/// How far the smooth solid's volume may be from the mesh's: a chord mesh is a little smaller
/// than the round body it stands for, a wrong surface is far off.
const VOLUME_SHARE: f64 = 0.04;

/// The connected bodies of a mesh, in the order their first face comes.
fn bodies(mesh: &Mesh) -> Vec<Mesh> {
    let mut parent: Vec<u32> = (0..mesh.vertices.len() as u32).collect();
    fn root(parent: &mut [u32], mut i: u32) -> u32 {
        while parent[i as usize] != i {
            parent[i as usize] = parent[parent[i as usize] as usize];
            i = parent[i as usize];
        }
        i
    }
    for face in &mesh.faces {
        let a = root(&mut parent, face[0]);
        for v in &face[1..] {
            let b = root(&mut parent, *v);
            parent[b as usize] = a;
        }
    }
    let mut parts: Vec<Mesh> = Vec::new();
    let mut part_of = std::collections::HashMap::new();
    for face in &mesh.faces {
        part_of.entry(root(&mut parent, face[0])).or_insert_with(|| {
            parts.push(Mesh { vertices: Vec::new(), faces: Vec::new(), normals: Vec::new(), colors: Vec::new(), corner_uvs: Vec::new() });
            parts.len() - 1
        });
    }
    // The points of a part keep their order: a swept body is recognised by its sections, which
    // follow one another point by point.
    let mut vertex = vec![0u32; mesh.vertices.len()];
    for (index, point) in mesh.vertices.iter().enumerate() {
        let Some(part) = part_of.get(&root(&mut parent, index as u32)) else { continue };
        vertex[index] = parts[*part].vertices.len() as u32;
        parts[*part].vertices.push(*point);
    }
    for face in &mesh.faces {
        let part = part_of[&root(&mut parent, face[0])];
        parts[part].faces.push(face.iter().map(|v| vertex[*v as usize]).collect());
    }
    parts
}

/// One body out of many: neighbours are joined in pairs side by side, then the pairs, and so on.
/// Joining them one after another would meet an ever larger body at every step. A body heavier
/// than all the others together (the band under its settings) waits and is met only once.
pub(super) fn union_all(mut parts: Vec<om9_core::brep::Brep>, deflection: f64, limits: &om9_core::budget::Limits)
    -> Result<om9_core::brep::Brep> {
    let workers = std::thread::available_parallelism().map_or(2, |count| count.get()).clamp(1, 8);
    // Two bodies OCCT cannot join by themselves often join once either has met a third one.
    let mut refused = 0;
    while parts.len() > 1 {
        // Only the last body is shown; those on the way are drawn coarse.
        let deflection = if parts.len() > 2 { deflection.max(0.5) } else { deflection };
        let mut next = Vec::with_capacity(parts.len().div_ceil(2) + 1);
        let (count, mut apart, mut why) = (parts.len(), Vec::new(), None);
        if parts.len() > 2 && refused == 0 {
            let weight = |part: &om9_core::brep::Brep| part.source().len();
            let total: usize = parts.iter().map(weight).sum();
            if let Some(heavy) = (0..parts.len()).max_by_key(|i| weight(&parts[*i])).filter(|i| weight(&parts[*i]) * 2 > total) {
                next.push(parts.remove(heavy));
            }
        }
        while !parts.is_empty() {
            let mut batch = Vec::with_capacity(workers);
            while batch.len() < workers && !parts.is_empty() {
                let rest = parts.split_off(parts.len().min(2));
                batch.push(std::mem::replace(&mut parts, rest));
            }
            let joined: Vec<std::result::Result<om9_core::brep::Brep, (Error, Vec<om9_core::brep::Brep>)>> = std::thread::scope(|scope| {
                let jobs: Vec<_> = batch.into_iter().map(|mut pair| scope.spawn(move || {
                    let Some(second) = (pair.len() == 2).then(|| pair.pop()).flatten() else {
                        return pair.pop().ok_or((Error::Missing("Boolean input"), Vec::new()));
                    };
                    match editing::boolean_checked_certified_union(&pair[0], &second, deflection, limits) {
                        Ok(BooleanOutcome::Body(body)) => Ok(body),
                        Ok(BooleanOutcome::Empty) => Err((Error::Invalid("boolean produced an empty body"), Vec::new())),
                        Err(error) => Err((Error::Io(format!("solid boolean: {error}")), vec![pair.swap_remove(0), second])),
                    }
                })).collect();
                jobs.into_iter().map(|job| job.join().unwrap_or(Err((Error::Invalid("Boolean worker stopped"), Vec::new())))).collect()
            });
            for body in joined {
                match body {
                    Ok(body) => next.push(body),
                    Err((error, pair)) if pair.is_empty() => return Err(error),
                    Err((error, mut pair)) => {
                        why = Some(error);
                        apart.append(&mut pair);
                    }
                }
            }
        }
        if let Some(error) = why {
            // Those that would not join are kept away from each other in the next round.
            let second = apart.split_off(apart.len() / 2);
            let mixed: Vec<_> = apart.into_iter().chain(next).chain(second).collect();
            refused = if mixed.len() < count { 0 } else { refused + 1 };
            if mixed.len() < 3 || refused > 2 { return Err(error); }
            next = mixed;
        }
        parts = next;
    }
    parts.pop().ok_or(Error::Missing("Boolean input"))
}

/// The smooth exact solid of a closed mesh body, in the mesh's own coordinates.
fn solid_of(mesh: &Mesh, limits: &om9_core::budget::Limits) -> Result<om9_core::brep::Brep> {
    let deflection = om9_kernel::creation::DEFAULT_DEFLECTION_MM;
    let parts = bodies(mesh);
    if parts.is_empty() || parts.len() > MAX_BODIES {
        return Err(Error::Budget("bodies in one mesh"));
    }
    let mut solids = Vec::with_capacity(parts.len());
    for part in &parts {
        let faces = om9_core::smooth_solid::smooth_faces(part)?;
        let solid = editing::sew_faces(&faces, true, 1e-4, deflection, limits)
            .map_err(|error| Error::Io(format!("smooth body: {error}")))?;
        let measured = om9_kernel::creation::measure_quick(&solid)
            .map_err(|error| Error::Io(format!("smooth body: {error}")))?.volume_mm3;
        let expected = om9_core::cutters::volume_mm3(part)?.abs();
        if (measured - expected).abs() > expected * VOLUME_SHARE {
            return Err(Error::Invalid("this mesh is not a smooth body the Boolean can use; use Mesh Boolean"));
        }
        solids.push(solid);
    }
    union_all(solids, deflection, limits)
}

/// The solid form of every cutter, made side by side: the smooth body where there is one, else the
/// faceted one.
pub(super) fn cutter_solids(meshes: &[Mesh], deflection: f64, limits: &om9_core::budget::Limits)
    -> Result<Vec<om9_core::brep::Brep>> {
    let workers = std::thread::available_parallelism().map_or(2, |count| count.get()).clamp(1, 8);
    let share = meshes.len().div_ceil(workers).max(1);
    let made: Vec<Result<Vec<om9_core::brep::Brep>>> = std::thread::scope(|scope| {
        let jobs: Vec<_> = meshes.chunks(share).map(|part| scope.spawn(move || {
            part.iter().map(|mesh| solid_of(mesh, limits).or_else(|_| {
                om9_kernel::brep::from_mesh(mesh, deflection, limits)
                    .map_err(|error| Error::Io(format!("cutter body: {error}")))
            })).collect()
        })).collect();
        jobs.into_iter().map(|job| job.join().unwrap_or(Err(Error::Invalid("Boolean worker stopped")))).collect()
    });
    let mut out = Vec::with_capacity(meshes.len());
    for part in made { out.extend(part?); }
    Ok(out)
}

/// The bodies of Metal from Gems as they go into the drawing: exact, the floor joined to its rim.
/// What has no exact form stays the mesh it was previewed as.
pub(super) fn metal_solids(bodies: &[Mesh], floor: Option<&Mesh>, limits: &om9_core::budget::Limits) -> Vec<Geometry> {
    if let Some(floor) = floor {
        let joined = solid_of(&bodies[0], limits).and_then(|rim| {
            union_all(vec![rim, solid_of(floor, limits)?], om9_kernel::creation::DEFAULT_DEFLECTION_MM, limits)
        });
        if let Ok(joined) = joined {
            return vec![Geometry::Brep(super::addon_session::new_brep(joined))];
        }
    }
    bodies.iter().chain(floor).map(|body| match solid_of(body, limits) {
        Ok(solid) => Geometry::Brep(super::addon_session::new_brep(solid)),
        Err(_) => Geometry::Mesh(body.clone()),
    }).collect()
}

/// The exact solids behind the swept meshes a builder made, by their place in its reply. A body
/// that has none (or whose exact form strays from what was previewed) is left out and stays a mesh.
pub(super) fn exact_forms(created: &[om9_addon_abi::session::Geo], limits: &om9_core::budget::Limits)
    -> std::collections::HashMap<usize, om9_core::brep::Brep> {
    let meshes: Vec<(usize, Mesh)> = created.iter().enumerate().filter_map(|(index, geo)| {
        if !matches!(geo, om9_addon_abi::session::Geo::Mesh { .. }) { return None; }
        match super::addon_session::to_geometry(geo, 1.0) {
            Ok((om9_core::geometry::Geometry::Mesh(mesh), None, _)) => Some((index, mesh)),
            _ => None,
        }
    }).collect();
    std::thread::scope(|scope| {
        let jobs: Vec<_> = meshes.iter().map(|(index, mesh)| scope.spawn(move || {
            let made = solid_of(mesh, limits);
            Some((*index, made.ok()?))
        })).collect();
        jobs.into_iter().filter_map(|job| job.join().ok().flatten()).collect()
    })
}

/// Whether a surface encloses a volume by itself: both directions close on themselves or shrink to
/// a point, like a ring swept all the way round.
fn surface_closes(surface: &om9_core::geometry::NurbsSurface) -> bool {
    let [nu, nv] = surface.size;
    let near = |a: usize, b: usize| {
        surface.poles[a].iter().zip(&surface.poles[b]).all(|(a, b)| (a - b).abs() < 1e-6)
    };
    let (row, column) = (|i: usize, j: usize| i * nv + j, |j: usize, i: usize| i * nv + j);
    let closes = |count: usize, last: usize, at: &dyn Fn(usize, usize) -> usize| {
        (0..count).all(|k| near(at(0, k), at(last, k)))
            || [0, last].iter().all(|end| (1..count).all(|k| near(at(*end, 0), at(*end, k))))
    };
    nu > 1 && nv > 1 && surface.poles.len() == nu * nv && closes(nv, nu - 1, &row) && closes(nu, nv - 1, &column)
}

/// The exact solid inside a closed surface, its creases made into edges.
fn solid_in_surface(surface: &om9_core::geometry::NurbsSurface, limits: &om9_core::budget::Limits)
    -> Result<om9_core::brep::Brep> {
    use om9_addon_abi::session::Geo;
    let whole = Geo::Surface {
        degree: surface.degree,
        size: surface.size,
        points: surface.poles.clone(),
        weights: surface.weights.clone(),
        knots: surface.knots.clone(),
    };
    let mut strips = om9_addon_geom::surfedit::split_at_kinks(&whole, 0);
    if strips.len() == 1 {
        // A round body without a crease (a revolved circle) is sewn from two halves.
        if let Ok((a, b)) = om9_addon_geom::surfedit::split_at(&strips[0], 0, 0.5) { strips = vec![a, b]; }
    }
    let mut faces = Vec::new();
    for strip in strips {
        for piece in om9_addon_geom::surfedit::split_at_kinks(&strip, 1) {
            match super::addon_session::to_geometry(&piece, 1.0)?.0 {
                Geometry::Surface(face) => faces.push((face, Vec::new())),
                _ => return Err(Error::Invalid("closed surface")),
            }
        }
    }
    editing::sew_faces(&faces, true, 1e-4, om9_kernel::creation::DEFAULT_DEFLECTION_MM, limits)
        .map_err(|error| Error::Io(format!("closed surface: {error}")))
}

/// The payload of a TSClay body, which stands for its smooth surface and not for its flat faces.
fn smooth_cage(entity: &om9_core::model::Entity) -> Option<&str> {
    let payload = super::addon_session::smooth_cage_payload(entity)?;
    let v: serde_json::Value = serde_json::from_str(payload).ok()?;
    (v.get("rhino_subd").and_then(|flag| flag.as_bool()) != Some(true)).then_some(payload)
}

/// The exact solid inside the smooth surface of a TSClay body, as "To NURBS" makes it.
fn solid_of_cage(mesh: &Mesh, payload: &str, limits: &om9_core::budget::Limits) -> Result<om9_core::brep::Brep> {
    use om9_addon_geom::subd::{Poly, patches, sharp};
    let v: serde_json::Value = serde_json::from_str(payload).map_err(|error| Error::Io(error.to_string()))?;
    let p = Poly { verts: mesh.vertices.clone(), faces: mesh.faces.clone() }.welded(1e-7);
    let s = v.get("sharpness").map(|j| sharp::sharp_from_json(j, &p)).unwrap_or_default();
    let mut faces = Vec::new();
    for piece in patches::limit_surfaces(&p, &s).map_err(Error::Io)? {
        match super::addon_session::to_geometry(&piece, 1.0)?.0 {
            Geometry::Surface(face) => faces.push((face, Vec::new())),
            _ => return Err(Error::Invalid("TSClay surface")),
        }
    }
    editing::sew_faces(&faces, true, 1e-4, om9_kernel::creation::DEFAULT_DEFLECTION_MM, limits)
        .map_err(|error| Error::Io(format!("TSClay body: {error}")))
}

impl Controller {
    /// Whether a Boolean can take the object: an exact solid, a surface closed all round, or a
    /// closed mesh body.
    pub(super) fn boolean_takes(&self, id: om9_core::identity::ObjectId) -> bool {
        match self.document().entities.get(&id).map(|entity| &entity.geometry) {
            Some(Geometry::Brep(_)) => true,
            Some(Geometry::Surface(surface)) => surface_closes(surface),
            Some(Geometry::Mesh(mesh)) => om9_core::settings::inspect_solid(mesh).is_ok_and(|report| report.closed),
            _ => false,
        }
    }

    /// The smooth exact solid of a closed mesh body, in the mesh's own coordinates.
    pub(super) fn mesh_as_solid(&self, mesh: &Mesh) -> Result<om9_core::brep::Brep> {
        solid_of(mesh, self.coordinator.limits())
    }

    /// Give the closed mesh bodies and surfaces among `ids` their solid form. The change folds into the Undo
    /// step of the Boolean that follows, so one Undo brings the editable bodies back.
    pub(super) fn ready_boolean_solids(&mut self, ids: &[om9_core::identity::ObjectId]) -> Result<()> {
        let mut mutations = Vec::new();
        let mut guards = Vec::new();
        for id in ids {
            let entity = self.document().entities.get(id);
            let solid = match entity.map(|entity| &entity.geometry) {
                Some(Geometry::Mesh(mesh)) if entity.is_some_and(|entity| smooth_cage(entity).is_some()) =>
                    solid_of_cage(mesh, entity.and_then(smooth_cage).unwrap_or_default(), self.coordinator.limits()),
                Some(Geometry::Mesh(mesh)) => self.mesh_as_solid(mesh),
                Some(Geometry::Surface(surface)) if surface_closes(surface) => solid_in_surface(surface, self.coordinator.limits()),
                None | Some(Geometry::Brep(_) | Geometry::NativeBrep(_)) => continue,
                Some(Geometry::Surface(_)) => return Err(Error::Io(format!(
                    "\"{}\" is an open surface: close it first (Cap Planar Holes, or a closed sweep), then run the Boolean",
                    self.document().entities[id].label))),
                Some(_) => return Err(Error::Io(format!(
                    "\"{}\" is not a solid: leave it out of the Boolean", self.document().entities[id].label))),
            }.map_err(|error| Error::Io(format!(
                "\"{}\" cannot join a Boolean: {error}", self.document().entities[id].label)))?;
            let (candidate, guard) = self.reserve_solid_candidate(solid)?;
            guards.push(guard);
            mutations.push(Mutation::Geometry { source: self.document().stamp(*id)?, geometry: Geometry::Brep(candidate) });
        }
        if mutations.is_empty() { return Ok(()); }
        let selected = self.selected_ordered();
        let result = self.commit_solid_result_with_reserved_sources(
            "OM9-SOLID-BODY", SOLID_FORM_LABEL, mutations, Some(selected), &mut guards);
        if result.is_err() { self.coordinator.prune_orphaned_brep_representations(); }
        result
    }
}
