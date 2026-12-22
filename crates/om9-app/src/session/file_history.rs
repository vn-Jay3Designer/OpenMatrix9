// SPDX-License-Identifier: LGPL-2.1-or-later
//! Undo/Redo steps stored in the open file.
//!
//! Off for every new file. When it is on, Save writes the steps behind the
//! normal archive on the save worker, and copies steps that are already in the
//! file. Open reads only a small index; a step is read back the first time
//! Undo or Redo goes past the steps still in memory.
use super::*;
use om9_archive::history::{self, DecodedStep, EncodedStep, HistoryIndex, HistorySettings, HistoryTail, Segment};
use om9_core::{budget::{Usage, memory::MemoryClass}, transaction::{Cancellation, ExternalMemoryReservation, OperationContext}};
use std::{cell::Cell, path::{Path, PathBuf}};

#[cfg(feature = "occt-brep")]
type BrepHost = crate::brep_restore_host::BrepRestoreHost;

fn physical() -> Option<(u64, u64)> {
    om9_native_owner::physical_memory().map(|sample| (sample.total_bytes, sample.available_bytes))
}

/// Where the stored steps of the open file are, and which of them continue
/// from the ends of the in-memory stacks.
#[derive(Clone)]
pub(crate) struct HistorySource {
    path: PathBuf,
    archive: u64,
    index: Arc<HistoryIndex>,
    /// First stored step beyond the in-memory stack, Undo then Redo.
    next: [usize; 2],
    /// Content of the state that step starts from.
    mark: [[u8; 32]; 2],
    /// Edit branch the stored Redo steps belong to. A new edit ends them, as
    /// it ends the in-memory Redo steps.
    branch: u64,
}
impl HistorySource {
    fn steps(&self, redo: bool) -> &[Segment] { if redo { &self.index.redo } else { &self.index.undo } }
    fn beyond(&self, redo: bool) -> &[Segment] { self.steps(redo).get(self.next[usize::from(redo)]..).unwrap_or(&[]) }
    /// Read the index of a file being opened. The open must not fail because
    /// the optional history is damaged; the caller reports the reason.
    pub(crate) fn of_opened(path: &Path, document: &Document) -> Result<Option<(HistorySettings, Self)>> {
        let Some((index, archive)) = history::read_index(path)? else { return Ok(None); };
        let mark = history::state_mark(document)?;
        Ok(Some((index.settings, Self { path: path.to_path_buf(), archive, index: Arc::new(index), next: [0, 0], mark: [mark; 2], branch: 0 })))
    }
}

#[derive(Default)]
pub(crate) struct FileHistory {
    /// `None` is off, which is how every new file starts.
    pub(super) settings: Option<HistorySettings>,
    pub(super) source: Option<HistorySource>,
    pub(super) notice: Option<String>,
    /// The next Save leaves history out of the file.
    pub(super) small: bool,
    matches: Cell<Option<(u64, [bool; 2])>>,
}
impl FileHistory {
    pub(super) fn opened(found: Result<Option<(HistorySettings, HistorySource)>>) -> Self {
        match found {
            Ok(Some((settings, source))) => Self { settings: Some(settings), source: Some(source), ..Self::default() },
            Ok(None) => Self::default(),
            Err(error) => Self { notice: Some(format!("History in this file could not be read: {error}")), ..Self::default() },
        }
    }
}

/// What the user sees about the open file's history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileHistoryStatus {
    pub settings: Option<HistorySettings>,
    pub stored_undo: usize,
    pub stored_redo: usize,
    pub stored_bytes: u64,
}

/// Input for writing history on the save worker.
pub(super) struct HistorySave {
    settings: HistorySettings,
    source: Option<HistorySource>,
    branch: u64,
    #[cfg(feature = "occt-brep")]
    proofs: Option<Arc<topology_cache::TopologyProofCache>>,
    #[cfg(feature = "occt-brep")]
    archives: Option<Arc<files::BrepArchiveCache>>,
}
/// Bytes to append to the archive, and the bookkeeping to use once published.
pub(super) struct BuiltHistory {
    bytes: Vec<u8>,
    source: HistorySource,
    settings: HistorySettings,
    notice: Option<String>,
    _reservation: ExternalMemoryReservation,
}

/// A verified staging file for either archive kind.
enum StagedArchive {
    Plain(om9_archive::canonical_brep::PreparedArchive, OperationContext),
    #[cfg(feature = "occt-brep")]
    Brep(crate::brep_restore_host::PreparedBrepSave),
}
pub(super) struct PreparedSave { file: StagedArchive, history: Option<BuiltHistory> }
impl PreparedSave {
    #[cfg(feature = "occt-brep")]
    pub(super) fn brep(file: crate::brep_restore_host::PreparedBrepSave) -> Self { Self { file: StagedArchive::Brep(file), history: None } }
    pub(super) fn plain(file: om9_archive::canonical_brep::PreparedArchive, context: OperationContext) -> Self {
        Self { file: StagedArchive::Plain(file, context), history: None }
    }
    pub(super) fn with_history(self, mut history: BuiltHistory, cancel: &Cancellation) -> Result<Self> {
        let bytes = std::mem::take(&mut history.bytes);
        let file = match self.file {
            StagedArchive::Plain(file, context) => StagedArchive::Plain(file.append(&bytes, cancel)?, context),
            #[cfg(feature = "occt-brep")]
            StagedArchive::Brep(file) => StagedArchive::Brep(file.append(&bytes, cancel)?),
        };
        Ok(Self { file, history: Some(history) })
    }
    pub(super) fn publish(self, coordinator: &TransactionCoordinator, cancel: &Cancellation) -> Result<Option<BuiltHistory>> {
        match self.file {
            StagedArchive::Plain(file, context) => {
                if cancel.is_canceled() { return Err(Error::Canceled); }
                if coordinator.capture_context(None)?.0 != context { return Err(Error::Stale("save context")); }
                file.publish(cancel)?;
            }
            #[cfg(feature = "occt-brep")]
            StagedArchive::Brep(file) => file.publish(coordinator, cancel)?,
        }
        Ok(self.history)
    }
}

impl HistorySave {
    /// Build the bytes that follow the archive. A step that cannot be stored
    /// ends the chain there and is reported; it never fails the save itself.
    pub(super) fn build(&self, coordinator: &TransactionCoordinator, document: DocumentId, destination: &Path,
        #[cfg(feature = "occt-brep")] host: Option<&BrepHost>, held: Usage, cancel: &Cancellation) -> Result<BuiltHistory> {
        let current = coordinator.world().documents.get(&document).ok_or(Error::Stale("history save document"))?;
        let mut tail = HistoryTail::new(self.settings);
        let mut reservation = coordinator.reserve_external_memory_with_held(MemoryClass::CpuCache, 1, physical(), held)?;
        let mut next = [0usize; 2];
        let mut mark = [[0u8; 32]; 2];
        let mut problem: Option<Error> = None;
        let mut limited = false;
        for redo in [false, true] {
            let side = usize::from(redo);
            let steps = coordinator.history_steps(document, redo);
            let stored = |id| self.source.as_ref().and_then(|source| source.steps(redo).iter().find(|segment| segment.id == id).map(|segment| (source, segment)));
            let mut near = Arc::clone(current);
            let mut skipped: Vec<&om9_core::transaction::HistoryStep> = Vec::new();
            let mut complete = true;
            let mut written = 0usize;
            for step in &steps {
                if cancel.is_canceled() { return Err(Error::Canceled); }
                let copied = stored(step.id()).and_then(|(source, segment)|
                    history::read_segment(&source.path, source.archive, segment, coordinator.limits()).ok().map(|bytes| EncodedStep::copied(segment, bytes)));
                let encoded = match copied {
                    Some(encoded) => { skipped.push(step); Ok(encoded) }
                    None => (|| {
                        for step in skipped.drain(..) { near = step.state_from(&near)?; }
                        let far = step.state_from(&near)?;
                        #[cfg(feature = "occt-brep")]
                        let sources = self.encode_sources(coordinator, &near, &far, host, held, cancel)?;
                        #[cfg(not(feature = "occt-brep"))]
                        let sources = { if history::step_sources(&near, &far).is_some() { return Err(Error::Unsupported("solid history without OCCT")); } Vec::new() };
                        let encoded = history::encode_step(step.id(), step.label(), &near, &far, &sources)?;
                        near = far;
                        Ok(encoded)
                    })(),
                };
                match encoded.and_then(|encoded| Self::push(coordinator, &mut tail, &mut reservation, redo, &encoded, held)) {
                    Ok(true) => written += 1,
                    Ok(false) => { limited = true; complete = false; break; }
                    Err(Error::Canceled) => return Err(Error::Canceled),
                    Err(error) => { problem.get_or_insert(error); complete = false; break; }
                }
            }
            next[side] = written;
            let Some(source) = self.source.as_ref().filter(|source| complete && (!redo || source.branch == self.branch) && !source.beyond(redo).is_empty()) else { continue; };
            for step in skipped { near = step.state_from(&near)?; }
            mark[side] = history::state_mark(&near)?;
            if mark[side] != source.mark[side] { continue; }
            for segment in source.beyond(redo) {
                if cancel.is_canceled() { return Err(Error::Canceled); }
                match history::read_segment(&source.path, source.archive, segment, coordinator.limits())
                    .and_then(|bytes| Self::push(coordinator, &mut tail, &mut reservation, redo, &EncodedStep::copied(segment, bytes), held)) {
                    Ok(true) => {}
                    Ok(false) => { limited = true; break; }
                    Err(error) => { problem.get_or_insert(error); break; }
                }
            }
        }
        let steps = tail.steps();
        let (bytes, index) = tail.finish()?;
        let megabytes = bytes.len() as f64 / 1_048_576.;
        let notice = match problem {
            Some(error) => format!("Saved with {steps} history steps ({megabytes:.1} MB); older steps could not be stored: {error}"),
            None if limited => format!("Saved with {steps} history steps ({megabytes:.1} MB); older steps are over this file's limit"),
            None => format!("Saved with {steps} history steps ({megabytes:.1} MB)"),
        };
        Ok(BuiltHistory { bytes, settings: self.settings, notice: Some(notice), _reservation: reservation,
            source: HistorySource { path: destination.to_path_buf(), archive: 0, index: Arc::new(index), next, mark, branch: self.branch } })
    }

    fn push(coordinator: &TransactionCoordinator, tail: &mut HistoryTail, reservation: &mut ExternalMemoryReservation,
        redo: bool, step: &EncodedStep, held: Usage) -> Result<bool> {
        let wanted = tail.allocated_bytes().max(tail.allocated_bytes().saturating_add(step.len() as u64) * 2).max(1);
        if wanted > reservation.bytes() {
            coordinator.grow_external_memory_with_held(reservation, wanted - reservation.bytes(), physical(), held)?;
        }
        let pushed = tail.push(redo, step)?;
        reservation.set_allocated_bytes(tail.allocated_bytes().min(reservation.bytes()))?;
        Ok(pushed)
    }

    #[cfg(feature = "occt-brep")]
    fn encode_sources(&self, coordinator: &TransactionCoordinator, near: &Document, far: &Document, host: Option<&BrepHost>,
        held: Usage, cancel: &Cancellation) -> Result<Vec<u8>> {
        use om9_kernel::brep::SharedTopologyProof;
        let Some(carrier) = history::step_sources(near, far) else { return Ok(Vec::new()); };
        let limits = *coordinator.limits();
        let mut admission = coordinator.reserve_external_memory_with_held(MemoryClass::CpuCache, 1, physical(), held)?;
        let mut sources = Vec::new();
        let mut from_archives = std::collections::BTreeSet::new();
        for entity in carrier.entities.values() {
            let Geometry::Brep(source) = &entity.geometry else { continue; };
            let proof = coordinator.retained_evidence_for_source::<SharedTopologyProof>(source)
                .or_else(|| self.proofs.as_ref().and_then(|cache| cache.find_shared_source(far, source).or_else(|| cache.find_shared_source(near, source))));
            let bound = proof.and_then(|proof| proof.bind_history_candidate(coordinator, &proof.stamp(), source, &limits, |live, pending| {
                let needed = live.saturating_add(pending).max(1);
                if needed > admission.bytes() {
                    let extra = needed - admission.bytes();
                    crate::brep_restore_host::grow_batched(coordinator, &mut admission, extra, held)?;
                }
                Ok(())
            }).ok());
            match bound { Some(source) => sources.push(source), None => { from_archives.insert(source.canonical_fingerprints().1); } }
        }
        // Reading an old archive back is only worth it for a solid it holds.
        let archives = std::iter::successors(self.archives.as_deref(), |cache| cache.previous.as_deref())
            .filter(|cache| cache.holds_any(&from_archives)).map(|cache| cache.archive_bytes());
        host.ok_or(Error::Unsupported("solid history host"))?.encode_history_sources(coordinator, &carrier, &sources, archives, held, cancel)
    }
}

/// Reading the next stored step. Nothing in the document changes until it is
/// attached, and then it runs as a normal Undo or Redo.
pub(super) struct HistoryLoad {
    redo: bool,
    context: OperationContext,
    before: Arc<Document>,
    cancel: Cancellation,
    receiver: std::sync::mpsc::Receiver<Result<LoadedStep>>,
}
impl HistoryLoad { pub(super) fn cancel(&self) { self.cancel.cancel(); } }
impl Drop for HistoryLoad { fn drop(&mut self) { self.cancel.cancel(); } }
struct LoadedStep {
    segment: Segment,
    document: Document,
    mark: [u8; 32],
    #[cfg(feature = "occt-brep")]
    solids: Option<(crate::brep_restore_host::BoundBrepOwners, Arc<files::BrepArchiveCache>)>,
}

fn load_step(coordinator: &TransactionCoordinator, path: &Path, archive: u64, segment: Segment, live: &Document,
    held: Usage, cancel: &Cancellation) -> Result<LoadedStep> {
    let limits = *coordinator.limits();
    let size = segment.length.checked_add(segment.raw_length.checked_mul(3).ok_or(Error::Overflow("history step"))?).ok_or(Error::Overflow("history step"))?;
    let _reservation = coordinator.reserve_external_memory_with_held(MemoryClass::CpuCache, size.max(1), physical(), held)?;
    let bytes = history::read_segment(path, archive, &segment, &limits)?;
    let step = DecodedStep::decode(&bytes, segment.raw_length, &limits)?;
    drop(bytes);
    if cancel.is_canceled() { return Err(Error::Canceled); }
    #[cfg(feature = "occt-brep")]
    if !step.sources().is_empty() {
        let host = BrepHost::admit_packaged(crate::brep_restore_host::solid_worker_limits())?;
        let bytes: Arc<[u8]> = step.sources().into();
        let mut owner = coordinator.reserve_external_memory_with_held(MemoryClass::CpuCache, bytes.len() as u64, physical(), held)?;
        owner.set_allocated_bytes(bytes.len() as u64)?;
        let bound = host.restore_bound_archive(coordinator, &bytes, true, held, cancel)?;
        let cache = files::shared_brep_archive_cache(coordinator, bound.document(), bytes, owner, held)?;
        let (restored, owners, _) = bound.into_replacement_parts();
        let document = step.apply(live, Some(&restored), &limits)?;
        let mark = history::state_mark(&document)?;
        return Ok(LoadedStep { segment, document, mark, solids: Some((owners, cache)) });
    }
    if !step.sources().is_empty() { return Err(Error::Unsupported("solid history without OCCT")); }
    let document = step.apply(live, None, &limits)?;
    let mark = history::state_mark(&document)?;
    Ok(LoadedStep { segment, document, mark, #[cfg(feature = "occt-brep")] solids: None })
}

impl Controller {
    /// The per-file switch. `None` is off; the steps leave the file at the
    /// next Save. The in-memory Undo and Redo are not affected.
    pub fn set_file_history(&mut self, settings: Option<HistorySettings>) -> Result<()> {
        if self.is_running() || self.file.operation.is_some() { return Err(Error::Busy); }
        if settings.is_some_and(|settings| settings.max_steps == 0 || settings.max_megabytes == 0 || settings.max_steps > 10_000 || settings.max_megabytes > 4096) {
            return Err(Error::Invalid("file history limits"));
        }
        if self.file.history.settings != settings {
            self.file.history.settings = settings;
            self.file.saved = None;
        }
        Ok(())
    }
    /// Remove every Undo/Redo step, in memory and at the next Save in the file.
    pub fn delete_file_history(&mut self) -> Result<()> {
        if self.is_running() || self.file.operation.is_some() { return Err(Error::Busy); }
        self.coordinator.clear_history()?;
        if self.file.history.source.take().is_some() { self.file.saved = None; }
        self.file.history.matches.set(None);
        Ok(())
    }
    pub fn file_history_status(&self) -> FileHistoryStatus {
        let source = self.file.history.source.as_ref();
        FileHistoryStatus {
            settings: self.file.history.settings,
            stored_undo: source.map_or(0, |source| source.index.undo.len()),
            stored_redo: source.map_or(0, |source| source.index.redo.len()),
            stored_bytes: source.map_or(0, |source| source.index.undo.iter().chain(&source.index.redo).map(|segment| segment.length).sum()),
        }
    }
    /// One line about the last Save or Open, shown once.
    pub fn take_file_history_notice(&mut self) -> Option<String> { self.file.history.notice.take() }
    /// Leave history out of the next Save or Save As.
    pub fn request_small_save(&mut self) { self.file.history.small = true; }

    /// True when Undo (or Redo) has a step, in memory or in the file.
    pub fn can_step_history(&self, redo: bool) -> bool {
        let stack = if redo { self.coordinator.redo_len() } else { self.coordinator.undo_len() };
        stack != 0 || self.stored_step_continues(redo)
    }
    fn stored_step_continues(&self, redo: bool) -> bool {
        let Some(source) = self.file.history.source.as_ref().filter(|source|
            (!redo || source.branch == self.coordinator.history_branch()) && !source.beyond(redo).is_empty()) else { return false; };
        let epoch = self.coordinator.epoch();
        let matches = match self.file.history.matches.get() {
            Some((at, matches)) if at == epoch => matches,
            _ => {
                let mark = history::state_mark(self.document()).ok();
                let matches = [mark == Some(source.mark[0]), mark == Some(source.mark[1])];
                self.file.history.matches.set(Some((epoch, matches)));
                matches
            }
        };
        matches[usize::from(redo)]
    }

    pub(super) fn history_save_job(&self) -> Option<HistorySave> {
        if self.file.history.small { return None; }
        let settings = self.file.history.settings?;
        Some(HistorySave { settings, source: self.file.history.source.clone(), branch: self.coordinator.history_branch(),
            #[cfg(feature = "occt-brep")]
            proofs: self.topology_cache.clone(),
            #[cfg(feature = "occt-brep")]
            archives: self.brep_archive_cache.clone() })
    }
    pub(super) fn finish_history_save(&mut self, built: Option<BuiltHistory>) {
        self.file.history.matches.set(None);
        self.file.history.small = false;
        let Some(BuiltHistory { mut source, settings, notice, .. }) = built else {
            // The file on disk has no steps any more.
            self.file.history.source = None;
            return;
        };
        match history::read_index(&source.path) {
            Ok(Some((index, archive))) if index == *source.index => { source.archive = archive; self.file.history.source = Some(source); }
            _ => self.file.history.source = None,
        }
        self.file.history.settings = Some(settings);
        self.file.history.notice = notice;
    }

    /// Start reading the stored step that continues from the current state.
    /// `false` means the next step, if any, is in memory.
    pub(super) fn begin_history_load(&mut self, redo: bool) -> Result<bool> {
        let stack = if redo { self.coordinator.redo_len() } else { self.coordinator.undo_len() };
        if stack != 0 || !self.stored_step_continues(redo) { return Ok(false); }
        let source = self.file.history.source.as_ref().ok_or(Error::Missing("file history"))?;
        let segment = source.beyond(redo).first().ok_or(Error::Missing("file history step"))?.clone();
        let (path, archive) = (source.path.clone(), source.archive);
        let held = self.scene_cache_usage()?;
        let context = self.coordinator.capture_context(None)?.0;
        let peer = self.coordinator.capture_transaction_preparation_peer(held)?;
        let before = self.coordinator.capture_retained_document(self.document)?;
        let live = Arc::clone(&before);
        let cancel = Cancellation::default();
        let worker_cancel = cancel.clone();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new().name("om9-history-load".into()).spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
                load_step(peer.coordinator(), &path, archive, segment, &live, held, &worker_cancel)))
                .unwrap_or_else(|_| Err(Error::Io("history load worker panicked".into())));
            drop(live);
            let _ = sender.send(result);
        }).map_err(|error| Error::Io(format!("history load worker start: {error}")))?;
        self.history_load = Some(HistoryLoad { redo, context, before, cancel, receiver });
        Ok(true)
    }

    /// Attach a finished load and start the normal step. `None` keeps waiting.
    pub(super) fn poll_history_load(&mut self) -> Option<Result<()>> {
        let load = self.history_load.take()?;
        let result = match load.receiver.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => { self.history_load = Some(load); return None; }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(Error::Io("history load worker exited".into())),
        };
        let started = (|| {
            if load.cancel.is_canceled() { return Err(Error::Canceled); }
            let step = result?;
            let current = self.coordinator.world().documents.get(&self.document);
            if self.coordinator.capture_context(None)?.0 != load.context || current.is_none_or(|current| !Arc::ptr_eq(current, &load.before)) {
                return Err(Error::Stale("history load context"));
            }
            self.coordinator.attach_history_step(load.redo, step.segment.id, &step.segment.label, step.document)?;
            #[cfg(feature = "occt-brep")]
            if let Some((owners, mut cache)) = step.solids {
                // The step's own archive also serves the next Save.
                if let Some(cache) = Arc::get_mut(&mut cache) { cache.previous = self.brep_archive_cache.take(); }
                self.brep_archive_cache = Some(cache);
                drop(owners);
            }
            let side = usize::from(load.redo);
            if let Some(source) = self.file.history.source.as_mut() { source.next[side] += 1; source.mark[side] = step.mark; }
            self.file.history.matches.set(None);
            self.request_history_worker(load.redo)
        })();
        #[cfg(feature = "occt-brep")]
        if started.is_err() { self.coordinator.prune_orphaned_brep_representations(); self.coordinator.prune_orphaned_native_representations(); }
        match started { Ok(()) => None, Err(error) => Some(Err(error)) }
    }
}
