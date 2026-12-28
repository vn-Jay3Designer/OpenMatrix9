// SPDX-License-Identifier: LGPL-2.1-or-later
//! Which solid allocations an inventory has charged already.
//!
//! Every edit keeps a whole document version for Undo, and nearly all solids
//! of two neighbouring versions are the same allocations. Walking each version
//! made every command cost history length times object count. An Undo entry
//! therefore remembers how the solids of its two versions differ, and an
//! inventory that has charged one of them charges the other from that
//! difference alone.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind { Source, Topology, Native }

#[derive(Debug, Clone, Copy)]
struct Allocation {
    id: (Kind, usize),
    bytes: u64,
}

/// Visit the allocations of every solid. Aliases repeat.
fn allocations(document: &Document, mut visit: impl FnMut(Allocation) -> Result<()>) -> Result<()> {
    let geometry = document.entities.values().chain(document.definitions.values().flat_map(|definition| &definition.members))
        .map(|entity| &entity.geometry).chain(document.results.values().map(|result| &result.geometry_snapshot));
    for geometry in geometry {
        match geometry {
            Geometry::Brep(brep) => {
                visit(Allocation { id: (Kind::Source, brep.source_allocation_key()), bytes: brep.source_allocation_bytes()? })?;
                visit(Allocation { id: (Kind::Topology, brep.topology_allocation_key()), bytes: brep.topology_allocation_bytes()? })?;
            }
            Geometry::NativeBrep(brep) =>
                visit(Allocation { id: (Kind::Native, brep.payload_allocation_key()), bytes: brep.payload_allocation_bytes()? })?,
            _ => {}
        }
    }
    Ok(())
}

/// What one document version holds: number of OCCT and native solids, and
/// the bytes of their distinct allocations.
#[derive(Debug, Clone, Copy, Default)]
struct Holding {
    breps: usize,
    native: usize,
    bytes: u64,
}

/// The solids that the two versions of an Undo entry do not share.
#[derive(Debug)]
pub(super) struct SolidDelta {
    before: (usize, Holding),
    after: (usize, Holding),
    /// Only in `after`, and only in `before`.
    added: Vec<Allocation>,
    removed: Vec<Allocation>,
}

impl SolidDelta {
    fn between(before: &Arc<Document>, after: &Arc<Document>) -> Result<Self> {
        let read = |document: &Document| -> Result<(Holding, HashMap<(Kind, usize), u64>)> {
            let (mut holding, mut held) = (Holding::default(), HashMap::new());
            allocations(document, |item| {
                match item.id.0 { Kind::Source => holding.breps += 1, Kind::Native => holding.native += 1, Kind::Topology => {} }
                if held.insert(item.id, item.bytes).is_none() {
                    holding.bytes = holding.bytes.checked_add(item.bytes).ok_or(Error::Overflow("solid storage"))?;
                }
                Ok(())
            })?;
            Ok((holding, held))
        };
        let only = |from: &HashMap<(Kind, usize), u64>, other: &HashMap<(Kind, usize), u64>| from.iter()
            .filter(|(id, _)| !other.contains_key(id)).map(|(id, bytes)| Allocation { id: *id, bytes: *bytes }).collect::<Vec<_>>();
        let ((before_holding, old), (after_holding, new)) = (read(before)?, read(after)?);
        Ok(Self { before: (Arc::as_ptr(before) as usize, before_holding), after: (Arc::as_ptr(after) as usize, after_holding),
            added: only(&new, &old), removed: only(&old, &new) })
    }
}

impl UndoEntry {
    /// `None` when the entry is not one document's change, or cannot be read;
    /// the caller then walks the documents.
    pub(super) fn solid_delta(&self) -> Option<Arc<SolidDelta>> {
        let ((id, before), (other, after)) = (self.before.first_key_value()?, self.after.first_key_value()?);
        if self.before.len() != 1 || self.after.len() != 1 || id != other { return None; }
        let mut cache = self.storage_cache.solids.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(delta) = cache.as_ref()
            && delta.before.0 == Arc::as_ptr(before) as usize && delta.after.0 == Arc::as_ptr(after) as usize {
            return Some(Arc::clone(delta));
        }
        let delta = Arc::new(SolidDelta::between(before, after).ok()?);
        *cache = Some(Arc::clone(&delta));
        Some(delta)
    }

    /// Number of OCCT and native solids in one of this entry's versions.
    pub(super) fn solid_counts(&self, document: &Arc<Document>) -> Option<(usize, usize)> {
        let (delta, address) = (self.solid_delta()?, Arc::as_ptr(document) as usize);
        [delta.before, delta.after].into_iter().find(|(known, _)| *known == address)
            .map(|(_, holding)| (holding.breps, holding.native))
    }
}

pub(super) fn solid_counts(document: &Arc<Document>, owner: Option<&UndoEntry>) -> (usize, usize) {
    owner.and_then(|owner| owner.solid_counts(document))
        .unwrap_or_else(|| (retained_breps(document).count(), retained_native_breps(document).count()))
}

/// One word per distinct live allocation, each of which is far larger.
#[derive(Default)]
pub(super) struct SolidLedger {
    charged: HashSet<(Kind, usize)>,
    /// Versions whose allocations are all in `charged`.
    documents: HashSet<usize>,
}

impl SolidLedger {
    /// Charge every solid of `document`. Returns the bytes that were charged
    /// before, each allocation once. `owner` is the Undo entry holding it.
    pub(super) fn charge(&mut self, document: &Arc<Document>, owner: Option<&UndoEntry>) -> Result<u64> {
        let address = Arc::as_ptr(document) as usize;
        let delta = owner.and_then(UndoEntry::solid_delta);
        let step = delta.as_ref().and_then(|delta| {
            if address == delta.after.0 && self.documents.contains(&delta.before.0) { Some((&delta.added, delta.after.1)) }
            else if address == delta.before.0 && self.documents.contains(&delta.after.0) { Some((&delta.removed, delta.before.1)) }
            else { None }
        });
        let Some((only_here, holding)) = step else {
            self.documents.insert(address);
            return self.charge_all(document);
        };
        #[cfg(debug_assertions)]
        let walked = Self { charged: self.charged.clone(), documents: HashSet::new() }.charge_all(document)?;
        let mut fresh = 0u64;
        for item in only_here {
            if self.charged.insert(item.id) { fresh = fresh.checked_add(item.bytes).ok_or(Error::Overflow("solid storage"))?; }
        }
        self.documents.insert(address);
        let shared = holding.bytes.checked_sub(fresh).ok_or(Error::Overflow("shared solid storage"))?;
        #[cfg(debug_assertions)]
        debug_assert_eq!(shared, walked, "solid difference disagrees with the document");
        Ok(shared)
    }

    fn charge_all(&mut self, document: &Document) -> Result<u64> {
        let mut own = HashSet::new();
        let mut shared = 0u64;
        allocations(document, |item| {
            if own.insert(item.id) && !self.charged.insert(item.id) {
                shared = shared.checked_add(item.bytes).ok_or(Error::Overflow("shared solid storage"))?;
            }
            Ok(())
        })?;
        Ok(shared)
    }

    /// Charge the allocations of a detached lease; true when it is the first.
    pub(super) fn charge_source(&mut self, key: usize) -> bool { self.charged.insert((Kind::Source, key)) }
    pub(super) fn charge_topology(&mut self, key: usize) -> bool { self.charged.insert((Kind::Topology, key)) }
    pub(super) fn charge_native(&mut self, key: usize) -> bool { self.charged.insert((Kind::Native, key)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(seed: usize) -> Geometry {
        use crate::brep::{Brep, BrepDisplay};
        let brep = Brep::from_native(format!("CASCADE Topology {seed} {}", "x".repeat(100 + seed)), BrepDisplay {
            source_sha256: [0; 32], deflection_mm: 0.1, points: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
            triangles: vec![[0, 1, 2, 0]], segments: vec![], vertices: vec![],
            topology: crate::brep::BrepTopology { faces: vec![uuid::Uuid::new_v4()], edges: vec![], vertex_ids: vec![], face_edges: vec![] }.into(),
        }, &Limits::default()).unwrap();
        Geometry::Brep(brep.into_canonical_and_representation().0)
    }

    fn world(document: &Document) -> World { World::new(vec![document.clone()], &Limits::default()).unwrap() }

    /// Edits that add, copy, replace and delete solids, as Undo entries.
    fn history() -> Vec<UndoEntry> {
        let mut document = Document::new("ledger");
        let mut versions = vec![world(&document)];
        let mut ids = Vec::new();
        for step in 0..12 {
            match step {
                4 | 7 => { document.entities.remove(&ids.remove(0)); }
                5 => document.entities.get_mut(&ids[0]).unwrap().geometry = solid(100),
                // The same allocation twice is one charge.
                6 => {
                    let copy = Entity::new("copy", document.entities[&ids[1]].geometry.clone(), None);
                    ids.push(copy.id);
                    document.entities.insert(copy.id, copy);
                }
                _ => {
                    let entity = Entity::new("solid", solid(step), None);
                    ids.push(entity.id);
                    document.entities.insert(entity.id, entity);
                }
            }
            document.revision += 1;
            versions.push(world(&document));
        }
        versions.windows(2).map(|pair| UndoEntry::between(TransactionId::new(), "edit".into(), &pair[0], &pair[1])).collect()
    }

    #[test]
    fn a_remembered_difference_charges_exactly_what_a_walk_does() {
        let entries = history();
        let forward: Vec<_> = entries.iter().flat_map(|entry| entry.before.values().chain(entry.after.values()).map(move |d| (d, entry))).collect();
        // Redo keeps the newest edit first, so its versions are met backwards.
        let backward: Vec<_> = entries.iter().rev().flat_map(|entry| entry.before.values().chain(entry.after.values()).map(move |d| (d, entry))).collect();
        for order in [forward, backward] {
            let (mut remembered, mut walked) = (SolidLedger::default(), SolidLedger::default());
            for (document, entry) in order {
                assert_eq!(remembered.charge(document, Some(entry)).unwrap(), walked.charge(document, None).unwrap());
                assert_eq!(remembered.charged, walked.charged);
                assert_eq!(solid_counts(document, Some(entry)), solid_counts(document, None));
            }
        }
    }

    #[test]
    fn a_long_history_reads_each_version_once() {
        let entries = history();
        let deltas: Vec<_> = entries.iter().map(|entry| entry.solid_delta().unwrap()).collect();
        assert!(deltas.iter().all(|delta| delta.added.len() + delta.removed.len() <= 4), "an edit of one solid is a small difference");
        for (entry, delta) in entries.iter().zip(&deltas) { assert!(Arc::ptr_eq(delta, &entry.solid_delta().unwrap())); }
        assert!(entries[0].clone().storage_cache.solids.lock().unwrap().is_none(), "a copied entry proves its own versions");
    }
}
