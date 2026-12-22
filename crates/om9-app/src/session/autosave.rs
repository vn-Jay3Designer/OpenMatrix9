// SPDX-License-Identifier: LGPL-2.1-or-later
//! A recovery copy of the open drawing, written off the interface thread. The
//! copy is a private file: it never changes the drawing's own path, its saved
//! state or its Undo steps, and editing goes on while it is written.
use super::*;
use om9_core::{budget::Usage, transaction::Cancellation};
use std::{path::PathBuf, sync::mpsc};

pub(crate) struct AutosaveJob {
    /// The drawing's state the copy holds.
    pub(crate) epoch: u64,
    cancel: Cancellation,
    receiver: mpsc::Receiver<Result<()>>,
}

impl AutosaveJob {
    pub(crate) fn poll(&self) -> Option<Result<()>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(Error::Io("autosave worker exited".into()))),
        }
    }
    pub(crate) fn cancel(&self) { self.cancel.cancel(); }
}
impl Drop for AutosaveJob {
    fn drop(&mut self) { self.cancel.cancel(); }
}

impl Controller {
    /// Nothing is running that owns the document or the file.
    pub(crate) fn can_autosave(&self) -> bool {
        !self.is_running() && self.addon_session().is_none() && !self.background_step_pending()
            && self.file_operation().is_none() && !self.file_open_worker_pending()
            && !self.foreign_import_pending()
    }

    pub(crate) fn start_autosave(&self, path: PathBuf) -> Result<AutosaveJob> {
        if !self.can_autosave() { return Err(Error::Busy); }
        let extra = Usage { bytes: path.capacity() as u64, ..Usage::default() };
        #[cfg(feature = "occt-brep")]
        let solids = if Self::document_has_brep_sources(self.document()) {
            Some((self.capture_brep_save_sources(extra)?,
                crate::brep_restore_host::BrepRestoreHost::admit_packaged(crate::brep_restore_host::solid_worker_limits())?))
        } else { None };
        let mut held = self.scene_cache_usage()?;
        held.add(extra, self.coordinator.limits())?;
        let peer = self.coordinator.capture_transaction_preparation_peer(held)?;
        let document = self.document;
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        std::thread::Builder::new().name("om9-autosave".into()).spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                #[cfg(feature = "occt-brep")]
                if let Some((capture, host)) = solids {
                    drop(peer);
                    return capture.prepare(&host, &path, &token)?.publish_copy(&token);
                }
                let coordinator = peer.coordinator();
                let current = coordinator.world().documents.get(&document).ok_or(Error::Stale("autosave document"))?;
                Self::stage_plain_archive(coordinator, current, &path, held, &token, || Ok(()))?.publish(&token)
            })).unwrap_or_else(|_| Err(Error::Io("autosave worker panicked".into())));
            let _ = sender.send(result);
        }).map_err(|error| Error::Io(format!("autosave worker start: {error}")))?;
        Ok(AutosaveJob { epoch: self.coordinator.epoch(), cancel, receiver })
    }

    /// A recovered copy opens as an unsaved drawing: Save asks where to keep
    /// it, so the copy itself is never the drawing's file.
    pub(crate) fn detach_recovered_file(&mut self) {
        self.file.path = None;
        self.file.saved = None;
        self.release_file_storage();
    }
}
