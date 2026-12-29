// SPDX-License-Identifier: LGPL-2.1-or-later
//! Smart Flow (Matrix): a flat Base surface is tied to a Destination surface, and what lies on
//! the Base appears on the Destination, again after every change. The tie, the rigid mark and
//! where each flowed object came from are kept with the objects, so they are saved with the file.
use super::Controller;
use super::addon_session::{exact_in_world, to_geometry, to_transform, trimmed_in_world};
use om9_addon_geom::cage::Cage;
use om9_addon_abi::session::{CageOp, Reply, Selected, SmartFlowLink, SmartFlowOp, Vec3, scale, sub};
use om9_addon_geom::flow::Sheet;
use om9_addon_geom::mesh::Frame;
use om9_core::geometry::Geometry;
use om9_core::identity::ObjectId;
use om9_core::model::{Entity, Extension};
use om9_core::transaction::Mutation;
use om9_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The tie, on the Destination surface.
const LINK: &str = om9_core::model::SMART_FLOW_SLOT;
/// On a flowed object: where it came from and what it was made of.
const ITEM: &str = om9_core::model::SMART_FLOW_ITEM_SLOT;
/// On an object on the Base: moved without being bent.
const RIGID: &str = om9_core::model::SMART_FLOW_RIGID_SLOT;
/// The Undo step of an update: it goes with the change that caused it.
pub(super) const UPDATE: &str = "Smart Flow update";

#[derive(Serialize, Deserialize, Clone)]
struct Tie {
    base: ObjectId,
    #[serde(flatten)]
    options: SmartFlowLink,
    live: bool,
}

const CAGE: &str = om9_core::model::CAGE_EDIT_SLOT;
const MIRRORED: &str = om9_core::model::MIRRORED_SLOT;

#[derive(Serialize, Deserialize, Clone)]
struct Mirrored {
    source: ObjectId,
    matrix: [f64; 16],
    made_of: String,
    /// The image as Symmetry left it.
    image: String,
}

/// The shape and place of an object, whatever its revision.
fn shape_of(e: &Entity) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for v in e.placement.0.iter().flatten() { v.to_bits().hash(&mut h); }
    format!("{:?}", e.geometry).hash(&mut h);
    format!("{:x}", h.finish())
}

/// The vertices of a cage's polyline, in world millimetres.
fn wire_points(e: &Entity, k: f64) -> Option<Vec<Vec3>> {
    match exact_in_world(&e.geometry, &e.placement, k)? {
        om9_addon_abi::session::Geo::Nurbs { degree: 1, points, .. } | om9_addon_abi::session::Geo::Polyline { points, .. } => Some(points),
        om9_addon_abi::session::Geo::Line { start, end } => Some(vec![start, end]),
        _ => None,
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct Item {
    dest: ObjectId,
    source: ObjectId,
    made_of: String,
}

fn read<T: serde::de::DeserializeOwned>(e: &Entity, slot: &str) -> Option<T> {
    serde_json::from_str(&e.extension(slot)?.payload).ok()
}

fn slot<T: Serialize>(value: &T) -> Result<Extension> {
    Extension::new(1, serde_json::to_string(value).map_err(|_| Error::Invalid("Smart Flow record"))?)
}

/// What a flowed object depends on: any change of it means making the object again.
fn stamp(e: &Entity) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for v in e.placement.0.iter().flatten() { v.to_bits().hash(&mut h); }
    e.extensions.contains_key(RIGID).hash(&mut h);
    format!("{:?}/{:x}", e.geometry_revision, h.finish())
}

impl Controller {
    /// An object as the flow sees it, in world millimetres.
    fn flow_object(&self, id: ObjectId, k: f64) -> Option<Selected> {
        use om9_scene::scene::RenderBuffers;
        let entity = self.document().entities.get(&id)?;
        #[cfg(feature = "occt-brep")]
        let entity = &*match &entity.geometry {
            Geometry::NativeBrep(_) => self.top11_exact_entity(entity).ok()?,
            _ => std::borrow::Cow::Borrowed(entity),
        };
        let mut s = Selected { id: id.to_string(), name: entity.label.clone(), bbox: [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]], ..Default::default() };
        s.kind = match &entity.geometry { Geometry::Curve(_) => "curve", Geometry::Mesh(_) => "mesh", Geometry::Point(_) => "point",
            Geometry::Surface(_) => "surface", _ => "brep" }.into();
        s.exact = trimmed_in_world(entity, k).or_else(|| exact_in_world(&entity.geometry, &entity.placement, k))
            .or_else(|| Self::joined_curve_in_world(entity, k));
        s.gem = entity.extension(om9_core::model::GEM_EXTENSION_SLOT).and_then(|x| serde_json::from_str(&x.payload).ok());
        let mesh = matches!(entity.geometry, Geometry::Mesh(_));
        for object in self.scene.as_ref()?.objects.iter().filter(|o| o.root == id) {
            let Ok(t) = object.display_transform() else { continue };
            let points = match object.buffers.as_ref() {
                RenderBuffers::Curve { points, .. } | RenderBuffers::Points { points, .. } => points,
                RenderBuffers::Mesh { vertices, .. } => vertices,
            };
            let world: Vec<Vec3> = points.iter().filter_map(|p| t.point(*p).ok()).map(|w| w.map(|v| v * k)).collect();
            for w in &world {
                for i in 0..3 {
                    s.bbox[0][i] = s.bbox[0][i].min(w[i]);
                    s.bbox[1][i] = s.bbox[1][i].max(w[i]);
                }
            }
            if mesh && let RenderBuffers::Mesh { triangles, .. } = object.buffers.as_ref() && world.len() == points.len() {
                let m = s.mesh.get_or_insert_with(Default::default);
                let first = m.vertices.len() as u32;
                m.vertices.extend(world);
                m.triangles.extend(triangles.iter().map(|(t, _)| [t[0] + first, t[1] + first, t[2] + first]));
            }
        }
        s.bbox[0][0].is_finite().then_some(s)
    }

    /// Carry out what a Smart Flow command asked for.
    pub(super) fn smart_flow_op(&mut self, op: &SmartFlowOp, reply: &Reply) -> Result<usize> {
        let find = |c: &Controller, id: &str| c.document().entities.keys().copied().find(|x| x.to_string() == *id).ok_or(Error::Missing("Smart Flow object"));
        let mut mutations = Vec::new();
        let mut put = |c: &Controller, id: ObjectId, name: &str, value: Option<Extension>| -> Result<()> {
            let e = c.document().entities.get(&id).ok_or(Error::Missing("Smart Flow object"))?;
            let mut extensions = e.extensions.clone();
            match value { Some(v) => { extensions.insert(name.to_owned(), v); } None => { extensions.remove(name); } }
            mutations.push(Mutation::Extensions { source: c.document().stamp(id)?, extensions });
            Ok(())
        };
        let label = match op {
            SmartFlowOp::Link { base, dest, options } => {
                let dest = find(self, dest)?;
                let base = match base {
                    Some(id) => find(self, id)?,
                    None => {
                        let k = self.document().page_unit.factor();
                        let (geometry, _, _) = to_geometry(reply.create.first().ok_or(Error::Missing("Base surface"))?, k)?;
                        let entity = Entity::new("Smart Flow Base", geometry, self.document().current_layer);
                        let id = entity.id;
                        put(self, dest, LINK, Some(slot(&Tie { base: id, options: options.clone(), live: true })?))?;
                        mutations.push(Mutation::Insert { document: self.document, entity });
                        return self.publish_new("Smart Flow", mutations);
                    }
                };
                put(self, dest, LINK, Some(slot(&Tie { base, options: options.clone(), live: true })?))?;
                "Smart Flow"
            }
            SmartFlowOp::Rigid { ids } => {
                for id in ids {
                    let id = find(self, id)?;
                    let on = self.document().entities.get(&id).is_some_and(|e| e.extensions.contains_key(RIGID));
                    put(self, id, RIGID, if on { None } else { Some(slot(&serde_json::json!({ "rigid": true }))?) })?;
                }
                "Smart Flow Rigid"
            }
            SmartFlowOp::Break { dest } => {
                let dest = find(self, dest)?;
                let mut tie: Tie = self.document().entities.get(&dest).and_then(|e| read(e, LINK))
                    .ok_or(Error::Invalid("this surface has no Smart Flow: select the Destination surface"))?;
                if !tie.live { return Err(Error::Invalid("Smart Flow is already off for this surface")); }
                tie.live = false;
                put(self, dest, LINK, Some(slot(&tie)?))?;
                "Smart Flow Break"
            }
            SmartFlowOp::Pull { dest, curves, edges } => {
                let k = self.document().page_unit.factor();
                let dest = find(self, dest)?;
                let tie: Tie = self.document().entities.get(&dest).and_then(|e| read(e, LINK))
                    .ok_or(Error::Invalid("this surface has no Smart Flow: select the Destination surface"))?;
                let (base, over) = (self.flow_object(tie.base, k).ok_or(Error::Missing("Base surface"))?, self.flow_object(dest, k).ok_or(Error::Missing("Destination surface"))?);
                let (from, to) = sheets(&base, &over)?;
                for id in curves {
                    let id = find(self, id)?;
                    let s = self.flow_object(id, k).filter(|s| s.kind == "curve").ok_or(Error::Invalid("select curves on the Destination surface"))?;
                    let geo = om9_addon_geom::cmd::deformed(&s, &|p| from.point(to.local(p))).ok_or(Error::Invalid("this curve cannot be pulled down"))?;
                    let (geometry, _, _) = to_geometry(&geo, k)?;
                    let source = &self.document().entities[&id];
                    let mut entity = Entity::new(&source.label, geometry, source.attributes.layer);
                    entity.attributes = source.attributes.clone();
                    // A guide line for the layout, not something to flow back.
                    entity.extensions.insert(ITEM.into(), slot(&Item { dest: tie.base, source: id, made_of: String::new() })?);
                    mutations.push(Mutation::Insert { document: self.document, entity });
                }
                for edge in edges {
                    let s = Selected { kind: "curve".into(), exact: Some(edge.clone()), ..Default::default() };
                    let geo = om9_addon_geom::cmd::deformed(&s, &|p| from.point(to.local(p))).ok_or(Error::Invalid("this edge cannot be pulled down"))?;
                    let (geometry, _, _) = to_geometry(&geo, k)?;
                    let mut entity = Entity::new("Curve", geometry, self.document().current_layer);
                    if entity.attributes.layer.is_some() { entity.attributes.color = None; }
                    entity.extensions.insert(ITEM.into(), slot(&Item { dest: tie.base, source: dest, made_of: String::new() })?);
                    mutations.push(Mutation::Insert { document: self.document, entity });
                }
                "Smart Flow Pull Down Curves"
            }
        };
        self.publish_new(label, mutations)
    }

    /// Bring every Destination in step with its Base after a change. Does nothing while a command
    /// runs, and nothing at all for a document without Smart Flow.
    pub fn update_smart_flow(&mut self) -> Result<usize> {
        if !self.smart_flow_due || self.is_running() || self.history_worker_pending() || self.join_history_worker_pending() {
            return Ok(0);
        }
        self.smart_flow_due = false;
        if self.update_followers()? > 0 {
            // A Smart Flow may start from what just changed.
            self.smart_flow_due = true;
        }
        let ties: Vec<(ObjectId, Tie)> = self.document().entities.values()
            .filter_map(|e| read::<Tie>(e, LINK).map(|t| (e.id, t))).collect();
        if ties.is_empty() { return Ok(0); }
        let k = self.document().page_unit.factor();
        let mut mutations = Vec::new();
        let surfaces: BTreeSet<ObjectId> = ties.iter().flat_map(|(d, t)| [*d, t.base]).collect();
        let mut refused = 0;
        for (dest, tie) in ties.iter().filter(|(_, t)| t.live) {
            let (Some(b), Some(d)) = (self.document().entities.get(&tie.base), self.document().entities.get(dest)) else { continue };
            let made_with = format!("{}|{}|{}", stamp(b), stamp(d), serde_json::to_string(&tie.options).unwrap_or_default());
            let (Some(base), Some(over)) = (self.flow_object(tie.base, k), self.flow_object(*dest, k)) else { continue };
            let Ok((from, to)) = sheets(&base, &over) else { continue };
            let mut old: BTreeMap<ObjectId, Vec<(ObjectId, String)>> = BTreeMap::new();
            for e in self.document().entities.values() {
                if let Some(i) = read::<Item>(e, ITEM).filter(|i| i.dest == *dest) { old.entry(i.source).or_default().push((e.id, i.made_of)); }
            }
            let [long, wide] = from.sizes();
            let (over_x, over_y) = (tie.options.add_x / long.max(1e-9), tie.options.add_y / wide.max(1e-9));
            let candidates: Vec<ObjectId> = self.document().entities.values()
                .filter(|e| !surfaces.contains(&e.id) && !e.extensions.contains_key(ITEM))
                .filter(|e| self.scene.as_ref().is_some_and(|s| s.objects.iter().any(|o| o.root == e.id)))
                .map(|e| e.id).collect();
            for id in candidates {
                let entity = &self.document().entities[&id];
                let made_of = format!("{}|{made_with}", stamp(entity));
                if old.get(&id).is_some_and(|o| o.len() == 1 && o[0].1 == made_of) { old.remove(&id); continue; }
                let Some(s) = self.flow_object(id, k) else { continue };
                if !lies_on(&from, &s, over_x, over_y) { continue; }
                let around = tie.options.around;
                let map = |p: Vec3| {
                    let mut l = from.local(p);
                    if !around { l[0] = l[0].clamp(0.0, 1.0); l[1] = l[1].clamp(0.0, 1.0); }
                    to.point(l)
                };
                let mut copy = if entity.extensions.contains_key(RIGID) || s.gem.is_some() {
                    let c = scale(om9_addon_abi::session::add(s.bbox[0], s.bbox[1]), 0.5);
                    let l = from.local(c);
                    let (a, b) = (from.frame(l[0], l[1]), to.frame(l[0], l[1]));
                    let m = om9_addon_geom::path::frame_matrix(&Frame { origin: c, ..a }, &Frame { origin: to.point(l), ..b }, 1.0);
                    let mut e = Entity::new(&entity.label, entity.geometry.clone(), entity.attributes.layer);
                    e.extensions = entity.extensions.clone();
                    e.extensions.remove(RIGID);
                    e.placement = to_transform(&m, k)?.compose(entity.placement)?;
                    e
                } else {
                    let geo = match &s.exact {
                        Some(g) => om9_addon_geom::deform::geo(g, &map, om9_addon_geom::deform::TOL.min(tie.options.tolerance)),
                        None => om9_addon_geom::cmd::deformed(&s, &map),
                    };
                    let made = geo.ok_or(Error::Invalid("this object cannot be bent")).and_then(|g| to_geometry(&g, k));
                    let Ok((geometry, _, _)) = made else { refused += 1; continue };
                    Entity::new(&entity.label, geometry, entity.attributes.layer)
                };
                copy.attributes = entity.attributes.clone();
                copy.extensions.insert(ITEM.into(), slot(&Item { dest: *dest, source: id, made_of })?);
                mutations.push(Mutation::Insert { document: self.document, entity: copy });
                for (gone, _) in old.remove(&id).unwrap_or_default() {
                    mutations.push(Mutation::Delete { source: self.document().stamp(gone)? });
                }
            }
            // What left the Base, or was deleted, leaves the Destination too.
            for (gone, _) in old.into_values().flatten() {
                mutations.push(Mutation::Delete { source: self.document().stamp(gone)? });
            }
        }
        let n = mutations.len();
        if n > 0 { self.publish_new(UPDATE, mutations)?; }
        self.smart_flow_due = false;
        if refused > 0 { return Err(Error::Io(format!("Smart Flow: {refused} objects on the Base cannot be bent; make them rigid with Smart Flow Rigid"))); }
        Ok(n)
    }

    /// Cages whose points moved shape their objects again; mirror images follow their originals.
    fn update_followers(&mut self) -> Result<usize> {
        let has = |name: &str| self.document().entities.values().filter(|e| e.extensions.contains_key(name)).map(|e| e.id).collect::<Vec<_>>();
        let (cages, images) = (has(CAGE), has(MIRRORED));
        if cages.is_empty() && images.is_empty() { return Ok(0); }
        let k = self.document().page_unit.factor();
        let (mut mutations, mut freed) = (Vec::new(), 0);
        for id in cages {
            let entity = &self.document().entities[&id];
            let Some(cage) = read::<Cage>(entity, CAGE) else { continue };
            let Some(points) = wire_points(entity, k) else { continue };
            let Some(mut now) = cage.read(&points).filter(|c| c.moved(&cage)) else { continue };
            let held = now.captives.len();
            let by_name: BTreeMap<String, ObjectId> = self.document().entities.keys().map(|x| (x.to_string(), *x)).collect();
            now.captives.retain(|c| by_name.get(&c.id).and_then(|x| self.flow_object(*x, k)).is_some_and(|s| Cage::holds(c, &s)));
            let (bent, carried, _) = now.shape();
            freed += held - now.captives.len();
            for (name, geo) in bent {
                let at = by_name[&name];
                let local = super::addon_session::geo_in_local(&geo, &self.document().entities[&at].placement, k)?;
                mutations.push(Mutation::Geometry { source: self.document().stamp(at)?, geometry: to_geometry(&local, k)?.0 });
            }
            for (name, m) in carried {
                let at = by_name[&name];
                mutations.push(Mutation::Placement { source: self.document().stamp(at)?, placement: to_transform(&m, k)?.compose(self.document().entities[&at].placement)? });
            }
            let source = self.document().stamp(id)?;
            let entity = &self.document().entities[&id];
            let mut extensions = entity.extensions.clone();
            extensions.insert(CAGE.into(), slot(&now)?);
            // The lines that meet in a point go with it.
            let local = super::addon_session::geo_in_local(&now.wire(), &entity.placement, k)?;
            mutations.push(Mutation::Geometry { source, geometry: to_geometry(&local, k)?.0 });
            mutations.push(Mutation::Extensions { source, extensions });
        }
        for id in images {
            let entity = &self.document().entities[&id];
            let Some(tie) = read::<Mirrored>(entity, MIRRORED) else { continue };
            let Some(original) = self.document().entities.get(&tie.source) else { continue };
            let now = stamp(original);
            if now == tie.made_of { continue; }
            let mut extensions = entity.extensions.clone();
            let source = self.document().stamp(id)?;
            let mut same = tie.clone();
            same.made_of = now;
            if tie.made_of.is_empty() || shape_of(entity) == tie.image {
                let geometry = original.geometry.clone();
                let placement = to_transform(&tie.matrix, k)?.compose(original.placement)?;
                // The first time only the stamps are missing: the image is right already.
                if !tie.made_of.is_empty() {
                    let mut e = entity.clone();
                    e.geometry = geometry.clone();
                    e.placement = placement;
                    same.image = shape_of(&e);
                    mutations.push(Mutation::Geometry { source, geometry });
                    mutations.push(Mutation::Placement { source, placement });
                } else {
                    same.image = shape_of(entity);
                }
                extensions.insert(MIRRORED.into(), slot(&same)?);
            } else {
                // The image was changed by hand: it goes its own way.
                extensions.remove(MIRRORED);
            }
            mutations.push(Mutation::Extensions { source, extensions });
        }
        let n = mutations.len();
        if n > 0 { self.publish_new(UPDATE, mutations)?; }
        if freed > 0 { self.addon_messages.push(format!("Cage Edit: {freed} objects were changed another way and no longer follow the cage")); }
        Ok(n)
    }

    /// Keep a cage's record, or let objects go: added to the command's own changes.
    pub(super) fn cage_mutations(&self, op: &CageOp, created: Option<&mut Entity>) -> Result<Vec<Mutation>> {
        let mut out = Vec::new();
        let ids: BTreeMap<String, ObjectId> = self.document().entities.keys().map(|x| (x.to_string(), *x)).collect();
        match op {
            CageOp::Keep { id: None, record } => {
                created.ok_or(Error::Missing("cage"))?.extensions.insert(CAGE.into(), slot(record)?);
            }
            CageOp::Keep { id: Some(id), record } => {
                let id = *ids.get(id).ok_or(Error::Missing("cage"))?;
                let mut extensions = self.document().entities[&id].extensions.clone();
                extensions.insert(CAGE.into(), slot(record)?);
                out.push(Mutation::Extensions { source: self.document().stamp(id)?, extensions });
            }
            CageOp::Release { ids: gone } => {
                for e in self.document().entities.values() {
                    let Some(mut cage) = read::<Cage>(e, CAGE) else { continue };
                    let all = gone.contains(&e.id.to_string());
                    let before = cage.captives.len();
                    cage.captives.retain(|c| !all && !gone.contains(&c.id));
                    if cage.captives.len() == before { continue; }
                    let mut extensions = e.extensions.clone();
                    extensions.insert(CAGE.into(), slot(&cage)?);
                    out.push(Mutation::Extensions { source: self.document().stamp(e.id)?, extensions });
                }
                if out.is_empty() { return Err(Error::Invalid("none of these objects follows a cage")); }
            }
        }
        Ok(out)
    }

    /// The tie of a mirror image to its original.
    pub(super) fn mirrored_slot(source: &Entity, matrix: [f64; 16]) -> Result<Extension> {
        slot(&Mirrored { source: source.id, matrix, made_of: String::new(), image: String::new() })
    }

    /// An Undo step that was only the update of a Smart Flow takes the change before it along, a
    /// Redo the update after it.
    pub(super) fn smart_flow_undoes_on(&self, redo: bool) -> bool {
        self.coordinator.history_steps(self.document, true).first().is_some_and(|s| s.label() == UPDATE)
            && (redo || !self.coordinator.history_steps(self.document, false).is_empty())
    }
}

fn sheets<'a>(base: &'a Selected, dest: &'a Selected) -> Result<(Sheet<'a>, Sheet<'a>)> {
    fn of(s: &Selected) -> Option<Sheet<'_>> { Sheet::of(s.exact.as_ref()?, None) }
    of(base).zip(of(dest).map(Sheet::round_out)).ok_or(Error::Invalid("Smart Flow needs two surfaces"))
}

/// Whether an object lies on the Base: its middle over it (or hanging off by the allowed
/// distance), and the Base's level within its height or close to it.
fn lies_on(base: &Sheet, s: &Selected, over_x: f64, over_y: f64) -> bool {
    let c = scale(om9_addon_abi::session::add(s.bbox[0], s.bbox[1]), 0.5);
    let l = base.local(c);
    if !(l[0] >= -over_x && l[0] <= 1.0 + over_x && l[1] >= -over_y && l[1] <= 1.0 + over_y) { return false; }
    let n = base.frame(l[0].clamp(0.0, 1.0), l[1].clamp(0.0, 1.0)).z;
    let half = sub(s.bbox[1], c);
    let reach: f64 = (0..3).map(|i| (half[i] * n[i]).abs()).sum();
    l[2].abs() <= reach + 1.0
}
