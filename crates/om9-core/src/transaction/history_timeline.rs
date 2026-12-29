// SPDX-License-Identifier: LGPL-2.1-or-later
//! Read the Undo/Redo stacks as an ordered chain of document states, and put a
//! state read back from a file at the open end of that chain.
use super::*;

/// One recorded step, seen from the current state. Reading it never copies a
/// document; a compact sculpt step is expanded only by `state_from`.
pub struct HistoryStep {
    id: TransactionId,
    label: String,
    redo: bool,
    target: Option<Arc<Document>>,
    delta: Option<Arc<sculpt_undo::PositionDelta>>,
}
impl HistoryStep {
    pub fn id(&self) -> TransactionId { self.id }
    pub fn label(&self) -> &str { &self.label }
    /// The document on the far side of this step. `near` is the state the step
    /// starts from: the current document, or the previous step's result.
    pub fn state_from(&self, near: &Arc<Document>) -> Result<Arc<Document>> {
        if let Some(target) = &self.target { return Ok(Arc::clone(target)); }
        let delta = self.delta.as_ref().ok_or(Error::Missing("history step state"))?;
        let mut state = (**near).clone();
        delta.apply(&mut state, self.redo)?;
        Ok(Arc::new(state))
    }
}

impl TransactionCoordinator {
    /// Changes whenever an edit discards the steps that Redo could reach.
    pub fn history_branch(&self) -> u64 { self.history_branch }

    /// Steps that lead away from the current document, nearest first. The
    /// chain ends at a step that creates or removes the document itself.
    pub fn history_steps(&self, document: DocumentId, redo: bool) -> Vec<HistoryStep> {
        let stack = if redo { &self.redo } else { &self.undo };
        let mut steps = Vec::with_capacity(stack.len());
        for entry in stack.iter().rev() {
            let (near, far) = if redo { (&entry.before, &entry.after) } else { (&entry.after, &entry.before) };
            let delta = entry.sculpt_delta.as_ref().filter(|delta| delta.document() == document);
            if delta.is_none() && !near.contains_key(&document) && !far.contains_key(&document) { continue; }
            let target = far.get(&document).cloned();
            if delta.is_none() && target.is_none() { break; }
            steps.push(HistoryStep { id: entry.id, label: entry.label.clone(), redo, target, delta: delta.cloned() });
        }
        steps
    }

    /// Evidence retained for this exact canonical allocation by any step. The
    /// consumer must validate the returned proof before using it.
    pub fn retained_evidence_for_source<T: std::any::Any + Send + Sync>(&self, source: &crate::brep::CanonicalBrep) -> Option<Arc<T>> {
        self.undo.iter().chain(&self.redo).rev().filter_map(|entry| entry.evidence.as_ref())
            .chain(self.overflow_evidence.entries.iter())
            .filter(|item| item.source_key == source.source_allocation_key() && item.topology_key == source.topology_allocation_key())
            .find_map(|item| Arc::downcast::<T>(Arc::clone(&item.owner)).ok())
    }

    /// Put a state read back from a file at the empty end of the Undo (or
    /// Redo) stack. Nothing visible changes until that step is run, and the
    /// step then goes through the same validation as any other history step.
    pub fn attach_history_step(&mut self, redo: bool, id: TransactionId, label: &str, state: Document) -> Result<()> {
        self.available()?;
        if self.scope.is_some() || self.history_pending.is_some() { return Err(Error::Busy); }
        if self.benchmark_no_undo { return Err(Error::Invalid("Undo is disabled")); }
        if !(if redo { &self.redo } else { &self.undo }).is_empty() { return Err(Error::Stale("history step position")); }
        if label.len() > self.limits.max_name_bytes { return Err(Error::Budget("history step label")); }
        let live = self.world.documents.get(&state.id).ok_or(Error::Missing("history step document"))?.clone();
        if live.owner_session != state.owner_session || live.session_generation != state.session_generation || live.epoch != state.epoch {
            return Err(Error::Stale("history step session"));
        }
        let state = Arc::new(state);
        self.register_external_document(&state)?;
        let near = BTreeMap::from([(live.id, Arc::clone(&live))]);
        let far = BTreeMap::from([(state.id, Arc::clone(&state))]);
        let (before, after) = if redo { (near, far) } else { (far, near) };
        let entry = UndoEntry { id, label: label.to_owned(), before, after, sculpt_delta: None,
            validation_cache: Default::default(), storage_cache: Default::default(), evidence: None };
        let mut usage = Usage::default();
        let world = World { documents: BTreeMap::from([(state.id, state)]) };
        let identities = self.identities.extend(&world, &self.limits, &mut usage)?;
        self.check_retention(&entry, true, &identities, &self.limits)?;
        let stack = if redo { &mut self.redo } else { &mut self.undo };
        stack.try_reserve(1).map_err(|_| Error::Budget("history step allocation"))?;
        stack.push(entry);
        self.identities = identities;
        self.undo_capture_generation = u64::MAX;
        Ok(())
    }

    /// Forget every Undo and Redo step without touching the document.
    pub fn clear_history(&mut self) -> Result<()> {
        self.available()?;
        if self.scope.is_some() { return Err(Error::Busy); }
        let held = Usage::default();
        self.ensure_history_evidence_capacity(self.undo_evidence_count, held)?;
        let mut deferred = self.prepare_deferred_undo_evidence(self.undo_evidence_count, held)?;
        while let Some(mut old) = self.redo.pop().or_else(|| self.undo.pop()) {
            self.rehome_current_evidence(&mut old);
            deferred.take(&mut old, &mut self.undo_evidence_upper, &mut self.undo_evidence_count);
        }
        self.prune_overflow_evidence(&mut deferred);
        drop(deferred);
        self.release_empty_history_evidence_capacity();
        self.undo_capture_generation = u64::MAX;
        let _ = self.refresh_undo_memory_inventory();
        Ok(())
    }

    /// Take the preparing step just before `entry` into it: one Undo then goes back to the bodies
    /// as they were before the Boolean asked for their solid form.
    pub(super) fn fold_solid_form(&mut self, entry: &mut UndoEntry, deferred: &mut DeferredUndoEvidence) {
        let folds = self.undo.last().is_some_and(|last| last.label == super::SOLID_FORM_LABEL
            && last.sculpt_delta.is_none() && entry.sculpt_delta.is_none()
            && last.after.len() == entry.before.len()
            && last.after.iter().all(|(id, document)| entry.before.get(id).is_some_and(|before| Arc::ptr_eq(before, document))));
        if !folds { return; }
        let Some(mut last) = self.undo.pop() else { return };
        entry.before = std::mem::take(&mut last.before);
        entry.validation_cache = Default::default();
        entry.storage_cache = Default::default();
        self.rehome_history_evidence(&mut last);
        deferred.take(&mut last, &mut self.undo_evidence_upper, &mut self.undo_evidence_count);
        self.undo_capture_generation = u64::MAX;
    }

    /// The document changed only in metadata that is not an Undo step (project
    /// notes, display settings). Both stacks still describe the same edits, so
    /// their near ends are moved to the new document instead of being dropped.
    pub(super) fn amend_history_ends(&mut self, old: &World, change: &UndoEntry) {
        for (id, next) in &change.after {
            let Some(previous) = old.documents.get(id) else { continue; };
            for redo in [false, true] {
                let stack = if redo { &mut self.redo } else { &mut self.undo };
                let Some(entry) = stack.iter_mut().rev().find(|entry| {
                    entry.before.contains_key(id) || entry.after.contains_key(id)
                        || entry.sculpt_delta.as_ref().is_some_and(|delta| delta.document() == *id)
                }) else { continue; };
                if let Some(delta) = entry.sculpt_delta.take() {
                    // A compact step replays onto its exact neighbour. Store
                    // the far state whole so the steps behind it still match.
                    let mut far = (**previous).clone();
                    if delta.apply(&mut far, redo).is_err() { entry.sculpt_delta = Some(delta); continue; }
                    if redo { entry.after.insert(*id, Arc::new(far)); } else { entry.before.insert(*id, Arc::new(far)); }
                }
                if redo { entry.before.insert(*id, Arc::clone(next)); } else { entry.after.insert(*id, Arc::clone(next)); }
                entry.validation_cache = Default::default();
                entry.storage_cache = Default::default();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{geometry::Geometry, resource::{Resource, ResourceKind}};

    fn metadata(c: &TransactionCoordinator, id: DocumentId, bytes: &[u8]) -> TransactionRequest {
        let revision = c.world().documents[&id].revision;
        let resource = Resource::from_bytes("project state", ResourceKind::OpaqueBinary, bytes, c.limits()).unwrap();
        let mut request = TransactionRequest::new("Project State", vec![Mutation::ResourceInsert { document: id, expected_revision: revision, resource }]);
        request.recording = false;
        request.keep_history = true;
        request
    }
    fn insert(c: &mut TransactionCoordinator, id: DocumentId, x: f64) {
        let entity = Entity::new("p", Geometry::Point([x, 0., 0.]), None);
        let p = c.prepare(TransactionRequest::new("Point", vec![Mutation::Insert { document: id, entity }])).unwrap();
        c.commit(p).unwrap();
    }

    #[test]
    fn a_metadata_save_keeps_undo_and_redo() {
        let limits = Limits::default();
        let doc = Document::new("keep");
        let id = doc.id;
        let mut c = TransactionCoordinator::new(World::new(vec![doc], &limits).unwrap(), limits).unwrap();
        for i in 0..4 { insert(&mut c, id, i as f64); }
        c.undo().unwrap();
        let p = c.prepare(metadata(&c, id, b"saved")).unwrap();
        c.commit(p).unwrap();
        assert_eq!((c.undo_len(), c.redo_len()), (3, 1));
        c.redo().unwrap();
        assert_eq!(c.world().documents[&id].entities.len(), 4);
        for _ in 0..4 { c.undo().unwrap(); }
        assert!(c.world().documents[&id].entities.is_empty());
        for _ in 0..4 { c.redo().unwrap(); }
        assert_eq!(c.world().documents[&id].entities.len(), 4);
    }

    #[test]
    fn a_metadata_save_keeps_compact_sculpt_steps() {
        use crate::geometry::Mesh;
        let limits = Limits::default();
        let mesh = Mesh { vertices: (0..400).map(|i| [(i % 20) as f64, (i / 20) as f64, 0.]).collect(),
            faces: (0..19).flat_map(|j| (0..19).map(move |i| { let a = j * 20 + i; vec![a, a + 1, a + 21, a + 20] })).collect(),
            normals: vec![], colors: vec![], corner_uvs: vec![] };
        let entity = Entity::new("Sculpt", Geometry::Mesh(mesh), None);
        let object = entity.id;
        let mut doc = Document::new("sculpt");
        let id = doc.id;
        doc.entities.insert(object, entity);
        let mut c = TransactionCoordinator::new(World::new(vec![doc], &limits).unwrap(), limits).unwrap();
        let heights = |c: &TransactionCoordinator| match &c.world().documents[&id].entities[&object].geometry {
            Geometry::Mesh(m) => m.vertices.iter().map(|v| v[2]).sum::<f64>(), _ => unreachable!() };
        for i in 0..4 {
            let doc = &c.world().documents[&id];
            let source = doc.stamp(object).unwrap();
            let Geometry::Mesh(mut m) = doc.entities[&object].geometry.clone() else { unreachable!() };
            m.vertices[30 + i][2] += 1.;
            let p = c.prepare(TransactionRequest::new("Brush", vec![Mutation::Geometry { source, geometry: Geometry::Mesh(m) }])).unwrap();
            c.commit(p).unwrap();
            assert!(c.compact_sculpt_undo(source).unwrap());
        }
        c.undo().unwrap();
        let p = c.prepare(metadata(&c, id, b"saved")).unwrap();
        c.commit(p).unwrap();
        c.redo().unwrap();
        assert_eq!(heights(&c), 4.);
        for _ in 0..4 { c.undo().unwrap(); }
        assert_eq!(heights(&c), 0.);
    }

    #[test]
    fn a_state_from_a_file_becomes_the_next_undo_step() {
        let limits = Limits::default();
        let doc = Document::new("attach");
        let id = doc.id;
        let mut c = TransactionCoordinator::new(World::new(vec![doc], &limits).unwrap(), limits).unwrap();
        insert(&mut c, id, 1.);
        let steps = c.history_steps(id, false);
        let state = steps[0].state_from(&c.world().documents[&id]).unwrap();
        let (step, label) = (steps[0].id(), steps[0].label().to_owned());
        assert!(matches!(c.attach_history_step(false, step, &label, (*state).clone()), Err(Error::Stale(_))));
        c.clear_history().unwrap();
        assert_eq!((c.undo_len(), c.redo_len()), (0, 0));
        c.attach_history_step(false, step, &label, (*state).clone()).unwrap();
        c.undo().unwrap();
        assert!(c.world().documents[&id].entities.is_empty());
        c.redo().unwrap();
        assert_eq!(c.world().documents[&id].entities.len(), 1);
    }
}
