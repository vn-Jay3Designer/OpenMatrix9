// SPDX-License-Identifier: LGPL-2.1-or-later
//! File ▸ Import of 3DM, OBJ and STL into the open document. One worker reads
//! and converts the file; the result is published as one Undo step.
use super::*;
use crate::foreign_files::{ForeignKind, ForeignReport};

#[cfg(feature = "occt-brep")]
type Prepared = (super::clipboard::PreparedBrepJobbag, ForeignReport);
#[cfg(not(feature = "occt-brep"))]
type Prepared = std::convert::Infallible;

pub(super) struct ForeignImportWorker {
    cancel: om9_core::transaction::Cancellation,
    receiver: std::sync::mpsc::Receiver<Result<Prepared>>,
    scene_publication: uuid::Uuid,
}
impl Drop for ForeignImportWorker {
    fn drop(&mut self) { self.cancel.cancel(); }
}

impl Controller {
    pub fn foreign_import_pending(&self) -> bool { self.foreign_import_worker.is_some() }

    pub fn cancel_foreign_import(&mut self) {
        if self.foreign_import_worker.take().is_some() {
            #[cfg(feature = "occt-brep")]
            self.coordinator.prune_orphaned_brep_representations();
        }
    }

    #[cfg(not(feature = "occt-brep"))]
    pub fn start_foreign_import(&mut self, _path: &std::path::Path) -> Result<()> {
        Err(Error::Unsupported("Import in a build without the solid kernel"))
    }
    /// Read `path` on a worker. The document stays as it is until
    /// [`Self::poll_foreign_import`] publishes the finished result.
    #[cfg(feature = "occt-brep")]
    pub fn start_foreign_import(&mut self, path: &std::path::Path) -> Result<()> {
        use om9_core::budget::memory::MemoryClass;
        let kind = ForeignKind::of(path).ok_or(Error::Unsupported("Import file type; choose .3dm, .obj or .stl"))?;
        if self.foreign_import_worker.is_some() || self.file_open_worker.is_some() || self.file_save_worker.is_some()
            || self.file.operation.is_some() || self.is_running() || self.history_rebuilding || self.history_has_pending() {
            return Err(Error::Busy);
        }
        let path = std::path::absolute(path).map_err(|error| Error::Io(error.to_string()))?;
        let held = self.scene_cache_usage()?;
        let target = self.document;
        let scene_publication = self.scene.as_ref().ok_or(Error::Missing("Import scene"))?.publication_id();
        let peer = self.coordinator.capture_transaction_preparation_peer(held)?;
        let cleanup = self.coordinator.memory_admission_peer_with_held(held)?;
        let cancel = om9_core::transaction::Cancellation::default();
        let worker_cancel = cancel.clone();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new().name("om9-import".into()).spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Prepared> {
                let coordinator = peer.coordinator();
                let crate::foreign_files::ForeignDocument { mut bound, cache, report } =
                    crate::foreign_files::load(&path, coordinator, held, &worker_cancel)?;
                if bound.document().entities.is_empty() { return Err(Error::Invalid("file has no objects to import")); }
                let document = coordinator.world().documents.get(&target).ok_or(Error::Missing("Import document"))?;
                crate::foreign_files::prepare_for_paste(bound.document_mut(), document, kind == ForeignKind::ThreeDm)?;
                // Pasted 2D text and pages are not involved, but a paste adds a
                // copy of the geometry before the source is released.
                let bytes = bound.document().validate(coordinator.limits())?.bytes.max(1);
                let physical = om9_native_owner::physical_memory().map(|sample| (sample.total_bytes, sample.available_bytes));
                let _copy = coordinator.reserve_external_memory_with_held(MemoryClass::CpuCache, bytes, physical, held)?;
                let mut prepared = Self::prepare_bound_paste(coordinator, bound, target, held, &worker_cancel)?;
                if let Some(cache) = cache { prepared = prepared.retain_cache(cache); }
                Ok((prepared, report))
            })).unwrap_or_else(|_| Err(Error::Io("Import worker panicked".into())));
            if result.is_err() {
                peer.coordinator().prune_orphaned_brep_representations();
                peer.coordinator().prune_orphaned_native_representations();
            }
            let result = result.map(|(prepared, report)| (prepared.retain_peer(peer), report));
            if let Err(unsent) = sender.send(result) {
                drop(unsent);
                cleanup.prune_orphaned_brep_representations();
                cleanup.prune_orphaned_native_representations();
            }
        }).map_err(|error| Error::Io(format!("Import worker start: {error}")))?;
        self.foreign_import_worker = Some(ForeignImportWorker { cancel, receiver, scene_publication });
        Ok(())
    }

    /// `None` while the worker runs.
    pub fn poll_foreign_import(&mut self) -> Option<Result<ForeignReport>> {
        let worker = self.foreign_import_worker.take()?;
        let result = match worker.receiver.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => { self.foreign_import_worker = Some(worker); return None; }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(Error::Io("Import worker exited".into())),
        };
        #[cfg(not(feature = "occt-brep"))]
        return Some(result.map(|never| match never {}));
        #[cfg(feature = "occt-brep")]
        {
            let outcome = result.and_then(|(prepared, report)| {
                if self.scene.as_ref().is_none_or(|scene| scene.publication_id() != worker.scene_publication) {
                    return Err(Error::Stale("Import document changed"));
                }
                self.insert_prepared_brep_jobbag(prepared, &worker.cancel)?;
                Ok(report)
            });
            if outcome.is_err() {
                self.coordinator.prune_orphaned_brep_representations();
                self.coordinator.prune_orphaned_native_representations();
            }
            Some(outcome)
        }
    }

    /// Import without a window: command line and tests.
    pub fn import_foreign_file(&mut self, path: &std::path::Path) -> Result<ForeignReport> {
        self.start_foreign_import(path)?;
        loop {
            if let Some(result) = self.poll_foreign_import() { return result; }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// What Open found in a file that is not `.om9`; until the first save.
    pub fn foreign_open(&self) -> Option<(&std::path::Path, &ForeignReport)> {
        self.file.foreign.as_ref().map(|(path, report)| (path.as_path(), report))
    }

    /// File name the Save dialog starts from. A document opened from another
    /// format is saved beside its source as `.om9`; the source stays as it is.
    pub fn suggested_save_path(&self) -> Option<std::path::PathBuf> {
        self.file.path.clone().or_else(|| self.file.foreign.as_ref().map(|(path, _)| path.with_extension("om9")))
    }
}
