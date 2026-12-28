// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bounds and circle centers of every snappable occurrence.
//!
//! One pointer position is near few objects, so this pass decides which
//! sources need their edges extracted at all. It runs over the whole scene in
//! batches on several workers, and remembers solids by their content: a new
//! prompt, an undo or an edit elsewhere does not read the same solid again.
use super::*;
use om9_core::budget::memory::MemoryClass;
use om9_core::geometry::Transform;
use om9_core::transaction::{CapturedBrepSource, CapturedNativeBrepSource, ExternalMemoryReservation};
use om9_scene::osnap::SnapSource;
use om9_scene::scene::SceneObject;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}, mpsc};
use std::time::{Duration, Instant};

/// Scratch admitted for each worker.
pub(crate) const WORKER_BYTES: u64 = 32 * 1024 * 1024;
const WORKERS: usize = 4;
/// Longest time one frame spends capturing sources, or waiting for a batch
/// that is about to finish.
const FRAME_SLICE: Duration = Duration::from_millis(4);
const REMEMBERED_BYTES: u64 = 16 * 1024 * 1024;

/// Source-space data. `None` is unknown, which never rejects a source.
struct ShapeBounds {
    local: Option<[f64; 6]>,
    centers: Option<Vec<Point3>>,
}

impl ShapeBounds {
    fn bytes(&self) -> u64 {
        let centers = self.centers.as_ref().map_or(0, |centers| centers.capacity() * std::mem::size_of::<Point3>());
        (std::mem::size_of::<Self>() + 128 + centers) as u64
    }
}

/// SHA-256 of the canonical source, with the tolerance bits for the native
/// sources that are converted at the document tolerance.
type ContentKey = ([u8; 32], u64);

#[derive(Default)]
struct Remembered {
    shapes: HashMap<ContentKey, Arc<ShapeBounds>>,
    bytes: u64,
}

static REMEMBERED: Mutex<Option<Remembered>> = Mutex::new(None);

fn recall(key: &ContentKey) -> Option<Arc<ShapeBounds>> {
    REMEMBERED.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.shapes.get(key).cloned()
}

fn remember(key: ContentKey, shape: &Arc<ShapeBounds>) {
    let bytes = shape.bytes();
    if bytes > REMEMBERED_BYTES { return; }
    let mut guard = REMEMBERED.lock().unwrap_or_else(|e| e.into_inner());
    let remembered = guard.get_or_insert_with(Remembered::default);
    if remembered.bytes + bytes > REMEMBERED_BYTES { *remembered = Remembered::default(); }
    if remembered.shapes.insert(key, Arc::clone(shape)).is_none() { remembered.bytes += bytes; }
}

fn include(bounds: &mut [f64; 6], point: Point3) {
    for axis in 0..3 {
        bounds[axis] = bounds[axis].min(point[axis]);
        bounds[axis + 3] = bounds[axis + 3].max(point[axis]);
    }
}

/// A rational curve or surface with positive weights stays in the box of its poles.
fn pole_bounds(poles: &[Point3], weights: &[f64], bounds: &mut [f64; 6]) -> bool {
    if weights.iter().any(|weight| !weight.is_finite() || *weight <= 0.) { return false; }
    for pole in poles { include(bounds, *pole); }
    true
}

fn curve_bounds(curve: &Curve, bounds: &mut [f64; 6]) -> bool {
    match curve {
        Curve::Line { start, end, .. } => { include(bounds, *start); include(bounds, *end); true }
        Curve::Circle { center, x, y, radius, .. } => {
            let reach: Point3 = std::array::from_fn(|axis| radius.abs() * (x[axis].abs() + y[axis].abs()));
            include(bounds, std::array::from_fn(|axis| center[axis] - reach[axis]));
            include(bounds, std::array::from_fn(|axis| center[axis] + reach[axis]));
            true
        }
        Curve::Nurbs(curve) => pole_bounds(&curve.poles, &curve.weights, bounds),
        Curve::Polycurve { segments, .. } => segments.iter().all(|segment| curve_bounds(segment, bounds)),
    }
}

/// Curves and surfaces need no worker: their poles are at hand.
fn pole_shape(geometry: &Geometry) -> Option<ShapeBounds> {
    let mut bounds = [f64::INFINITY, f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let known = match geometry {
        Geometry::Curve(curve) => curve_bounds(curve, &mut bounds),
        Geometry::Surface(surface) => pole_bounds(&surface.poles, &surface.weights, &mut bounds),
        _ => return None,
    };
    let local = (known && bounds.iter().all(|value| value.is_finite())).then_some(bounds);
    // The scene query already evaluates the centers of circular curves.
    Some(ShapeBounds { local, centers: Some(Vec::new()) })
}

enum SolidSource {
    Brep(CapturedBrepSource),
    Native(CapturedNativeBrepSource),
}

struct SolidTask {
    source: SnapSource,
    captured: SolidSource,
}

/// Identity of everything the answers depend on besides the solids.
#[derive(Clone, Copy, PartialEq)]
struct SceneKey {
    epoch: u64,
    publication: uuid::Uuid,
    tolerance: u64,
}

enum Message {
    Shape(SnapSource, Arc<ShapeBounds>),
    Finished(Result<ExternalMemoryReservation>),
}

struct Batch {
    cancel: Arc<AtomicBool>,
    receiver: mpsc::Receiver<Message>,
    workers: usize,
}

impl Drop for Batch {
    fn drop(&mut self) { self.cancel.store(true, Ordering::Release); }
}

type OccurrenceKey = (om9_core::identity::ObjectId, Vec<om9_core::identity::ObjectId>, om9_core::identity::ObjectId);

fn occurrence_key(source: &SnapSource) -> OccurrenceKey { (source.root, source.path.clone(), source.leaf) }

#[derive(Default)]
pub(crate) struct EdgeBoundsCache {
    scene: Option<SceneKey>,
    ready: HashMap<OccurrenceKey, (SnapSource, Arc<ShapeBounds>)>,
    batch: Option<Batch>,
    /// Accounting of the shapes that finished batches left in `ready`.
    held: Vec<ExternalMemoryReservation>,
}

impl EdgeBoundsCache {
    /// Forget the scene. Solids that were read stay known by their content.
    pub fn cancel(&mut self) { *self = Self::default(); }

    fn find(&self, source: &SnapSource) -> Option<&Arc<ShapeBounds>> {
        self.ready.get(&occurrence_key(source)).filter(|(known, _)| known == source).map(|(_, shape)| shape)
    }

    fn keep(&mut self, source: &SnapSource, shape: Arc<ShapeBounds>) {
        self.ready.insert(occurrence_key(source), (source.clone(), shape));
    }

    fn receive(&mut self, wait_until: Option<Instant>) -> Result<()> {
        while let Some(batch) = &mut self.batch {
            let message = match batch.receiver.try_recv() {
                Ok(message) => message,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.batch = None;
                    return Err(Error::Io("edge bounds worker disconnected".into()));
                }
                Err(mpsc::TryRecvError::Empty) => {
                    let left = wait_until.map_or(Duration::ZERO, |until| until.saturating_duration_since(Instant::now()));
                    if left.is_zero() { return Ok(()); }
                    match batch.receiver.recv_timeout(left) { Ok(message) => message, Err(_) => return Ok(()) }
                }
            };
            match message {
                Message::Shape(source, shape) => self.keep(&source, shape),
                Message::Finished(result) => {
                    batch.workers -= 1;
                    if batch.workers == 0 { self.batch = None; }
                    match result {
                        Ok(reservation) => self.held.push(reservation),
                        Err(error) => { self.batch = None; return Err(error); }
                    }
                }
            }
        }
        Ok(())
    }

    /// Make the bounds of `sources` available: each is a scene object index
    /// with its occurrence. `Ok(false)` means workers are still reading.
    /// `reserve` admits `WORKER_BYTES` of kernel memory for one worker.
    pub fn prepare(&mut self, controller: &Controller, sources: &[(usize, SnapSource)],
        mut reserve: impl FnMut() -> Result<ExternalMemoryReservation>) -> Result<bool> {
        let scene = controller.scene().ok_or(Error::Missing("edge bounds scene"))?;
        let tolerance = controller.document().effective_tolerance()?.absolute_mm;
        let key = SceneKey { epoch: scene.epoch, publication: scene.publication_id(), tolerance: tolerance.to_bits() };
        if self.scene != Some(key) {
            self.cancel();
            self.scene = Some(key);
        }
        let until = Instant::now() + FRAME_SLICE;
        self.receive(None)?;
        let mut tasks = Vec::new();
        let mut same = HashSet::new();
        for (index, source) in sources {
            if self.find(source).is_some() { continue; }
            let object = scene.objects.get(*index).ok_or(Error::Stale("edge bounds occurrence"))?;
            let entity = scene.entity_for(&scene.document, object)?;
            if let Some(shape) = pole_shape(&entity.geometry) {
                self.keep(source, Arc::new(shape));
                continue;
            }
            if let Geometry::Brep(brep) = &entity.geometry {
                let (fingerprint, _) = brep.canonical_fingerprints();
                if let Some(shape) = recall(&(fingerprint, 0)) { self.keep(source, shape); continue; }
                // Copies of one solid wait for its first reading.
                if !same.insert(fingerprint) { continue; }
            }
            if self.batch.is_some() || !tasks.is_empty() && Instant::now() >= until { continue; }
            let captured = match &entity.geometry {
                Geometry::Brep(_) => SolidSource::Brep(scene.capture_brep_source_for(controller.coordinator(), object)?),
                Geometry::NativeBrep(_) => SolidSource::Native(scene.capture_native_brep_source_for(controller.coordinator(), object)?),
                _ => return Err(Error::Invalid("edge bounds source")),
            };
            tasks.try_reserve(1).map_err(|_| Error::Budget("edge bounds batch"))?;
            tasks.push(SolidTask { source: source.clone(), captured });
        }
        if !tasks.is_empty() { self.batch = Self::start(controller, tasks, tolerance, &mut reserve)?; }
        if self.batch.is_some() { self.receive(Some(until.max(Instant::now() + FRAME_SLICE / 2)))?; }
        Ok(sources.iter().all(|(_, source)| self.find(source).is_some()))
    }

    fn start(controller: &Controller, tasks: Vec<SolidTask>, tolerance: f64,
        reserve: &mut dyn FnMut() -> Result<ExternalMemoryReservation>) -> Result<Option<Batch>> {
        let account = controller.coordinator().external_memory_account();
        let permit = match account.try_acquire_surface_snap() {
            Ok(permit) => Arc::new(permit),
            Err(Error::Invalid("surface snap already active")) => return Ok(None),
            Err(error) => return Err(error),
        };
        // Leave a core to the window; more workers only add memory.
        let wanted = std::thread::available_parallelism().map_or(1, |cores| cores.get().saturating_sub(1))
            .clamp(1, WORKERS).min(tasks.len());
        let mut reservations = vec![reserve()?];
        while reservations.len() < wanted {
            let Ok(reservation) = reserve() else { break };
            reservations.push(reservation);
        }
        if reservations.iter().any(|one| one.class() != MemoryClass::Kernel || !one.belongs_to(&account)) {
            return Err(Error::Invalid("edge bounds admission"));
        }
        let limits = *controller.coordinator().limits();
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let tasks = Arc::new(tasks);
        let next = Arc::new(AtomicUsize::new(0));
        // Dropping an incomplete batch cancels the workers already running.
        let mut batch = Batch { cancel: Arc::clone(&cancel), receiver, workers: 0 };
        for mut reservation in reservations {
            let (tasks, next, cancel, sender, permit) = (Arc::clone(&tasks), Arc::clone(&next), Arc::clone(&cancel),
                sender.clone(), Arc::clone(&permit));
            std::thread::Builder::new().name("om9-edge-bounds".into()).spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<ExternalMemoryReservation> {
                    let mut retained = 0u64;
                    while let Some(task) = tasks.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if cancel.load(Ordering::Acquire) { return Err(Error::Canceled); }
                        let shape = read_solid(&task.captured, tolerance, &limits, &mut |live, pending| {
                            if cancel.load(Ordering::Acquire) { return Err(Error::Canceled); }
                            let allocated = retained.checked_add(live).ok_or(Error::Overflow("edge bounds admission"))?;
                            if allocated.checked_add(pending).is_none_or(|bytes| bytes > reservation.bytes()) {
                                return Err(Error::Budget("edge bounds admission"));
                            }
                            reservation.set_allocated_bytes(allocated)?;
                            reservation.recheck_pending()
                        })?;
                        retained = retained.saturating_add(shape.bytes());
                        reservation.set_allocated_bytes(retained)?;
                        if sender.send(Message::Shape(task.source.clone(), shape)).is_err() { return Err(Error::Canceled); }
                    }
                    reservation.set_allocated_bytes(retained)?;
                    reservation.shrink_to(retained)?;
                    Ok(reservation)
                })).unwrap_or_else(|_| Err(Error::Io("edge bounds worker panicked".into())));
                drop((tasks, permit));
                let _ = sender.send(Message::Finished(result));
            }).map_err(|error| Error::Io(format!("edge bounds worker: {error}")))?;
            batch.workers += 1;
        }
        Ok(Some(batch))
    }

    /// Whether an edge of `source`, or with `centers` the center of one of its
    /// circular edges, can lie within `radius` of the cursor. `None` means the
    /// source was not prepared for the current scene.
    pub fn may_hit(&self, source: &SnapSource, object: &SceneObject, camera: &om9_scene::camera::Camera,
        viewport: om9_scene::camera::Viewport, cursor: [f64; 2], radius: f64, centers: bool) -> Result<Option<bool>> {
        let (Some(shape), Some(scene)) = (self.find(source), self.scene) else { return Ok(None) };
        let Some(bounds) = shape.local else { return Ok(Some(true)) };
        let transform = object.display_transform()?;
        let projector = camera.projector(viewport)?;
        let radius = radius + 1e-7;
        if box_may_hit(&projector, &transform, bounds, f64::from_bits(scene.tolerance), cursor, radius) { return Ok(Some(true)); }
        if !centers { return Ok(Some(false)); }
        let Some(centers) = &shape.centers else { return Ok(Some(true)) };
        // A clipped or rejected center cannot be snapped to either.
        Ok(Some(centers.iter().any(|center| transform.point(*center).and_then(|world| projector.project(world))
            .is_ok_and(|point| point.is_some_and(|point| (point.screen[0] - cursor[0]).hypot(point.screen[1] - cursor[1]) <= radius)))))
    }
}

fn box_may_hit(projector: &om9_scene::camera::PointProjector<'_>, transform: &Transform, bounds: [f64; 6],
    tolerance: f64, cursor: [f64; 2], radius: f64) -> bool {
    let magnitude = bounds.iter().map(|value| value.abs()).fold(1f64, f64::max);
    let margin = tolerance.max(magnitude * 1e-12);
    if !margin.is_finite() { return true; }
    let mut corners = [[0.; 3]; 8];
    for (index, corner) in corners.iter_mut().enumerate() {
        let local = std::array::from_fn(|axis| if index & (1 << axis) == 0 { bounds[axis] - margin }
            else { bounds[axis + 3] + margin });
        let Ok(world) = transform.point(local) else { return true };
        *corner = world;
    }
    match projector.project_box(corners) {
        Ok(Some(screen)) => (0..2).all(|axis| cursor[axis] >= screen[0][axis] - radius && cursor[axis] <= screen[1][axis] + radius),
        Ok(None) | Err(_) => true,
    }
}

fn read_solid(captured: &SolidSource, tolerance: f64, limits: &om9_core::budget::Limits,
    admit: &mut dyn FnMut(u64, u64) -> Result<()>) -> Result<Arc<ShapeBounds>> {
    let read = |text: &str, base: u64, admit: &mut dyn FnMut(u64, u64) -> Result<()>| -> Result<ShapeBounds> {
        admit(base, 0)?;
        let local = om9_kernel::brep::world_bounds_source(text, &Transform::identity(), limits).ok();
        let centers = om9_kernel::editing::circular_edge_centers_from_source_admitted(text, limits,
            |live, pending| admit(base.saturating_add(live), pending)).ok();
        // A canceled reading ends here rather than as an unknown answer.
        admit(base, 0)?;
        Ok(ShapeBounds { local, centers })
    };
    match captured {
        SolidSource::Brep(brep) => {
            let key = (brep.source_fingerprint(), 0);
            if let Some(shape) = recall(&key) { return Ok(shape); }
            let shape = Arc::new(read(brep.source(), 0, admit)?);
            remember(key, &shape);
            Ok(shape)
        }
        SolidSource::Native(native) => {
            use sha2::Digest;
            let key = (sha2::Sha256::digest(native.payload()).into(), tolerance.to_bits());
            if let Some(shape) = recall(&key) { return Ok(shape); }
            let text = om9_kernel::brep::from_3dm_source_typed_admitted(native.payload(), tolerance, limits,
                |live, pending| admit(live, pending))?;
            let shape = Arc::new(read(&text, text.capacity() as u64, admit)?);
            remember(key, &shape);
            Ok(shape)
        }
    }
}
