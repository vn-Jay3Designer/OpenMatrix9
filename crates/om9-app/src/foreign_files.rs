// SPDX-License-Identifier: LGPL-2.1-or-later
//! Open and Import of files other than `.om9`: Rhino 3DM, OBJ and STL.
//!
//! The work runs on a file worker. It reads the source into a
//! [`SceneFile`], converts every Rhino solid to an editable OCCT solid on
//! several threads, and returns a detached, bound document that Open publishes
//! as a replacement and Import pastes as one Undo step. The source file is
//! never written.

use om9_exchange::scene_import::{self, SceneFile};
use std::path::Path;

/// File types that Open and Import accept, in dialog order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForeignKind { ThreeDm, Obj, Stl }
impl ForeignKind {
    pub fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        [("3dm", Self::ThreeDm), ("obj", Self::Obj), ("stl", Self::Stl)].into_iter()
            .find(|(name, _)| extension.eq_ignore_ascii_case(name)).map(|(_, kind)| kind)
    }
}

/// What the user is told after a foreign file is opened or imported.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ForeignReport {
    pub rhino_version: Option<u32>,
    pub objects: usize,
    pub solids: usize,
    /// Solids OCCT refuses as a whole, opened as their exact faces.
    pub open_faces: u64,
    /// Solids that could not be converted and are shown as their mesh.
    pub mesh_only: u64,
    pub subds: u64,
    pub units_assumed: bool,
    pub damaged: bool,
    pub skipped: std::collections::BTreeMap<String, u64>,
}
impl ForeignReport {
    fn new(scene: &SceneFile) -> Self {
        Self { rhino_version: scene.rhino_version, units_assumed: scene.rhino_version.is_some() && !scene.units_known,
            damaged: scene.damaged, ..Self::default() }
    }
    pub(crate) fn of_receipt(receipt: &om9_exchange::ImportReceipt) -> Self {
        let mut skipped = std::collections::BTreeMap::new();
        if receipt.unavailable_objects != 0 { skipped.insert("unsupported".to_owned(), receipt.unavailable_objects as u64); }
        Self { rhino_version: Some(receipt.archive_version / 10), objects: receipt.root_objects, solids: receipt.breps_displayable,
            mesh_only: receipt.display_meshes as u64, skipped, ..Self::default() }
    }
    /// One line for the status bar and the command history.
    pub fn summary(&self, vi: bool) -> String {
        let count = |en: &str, vn: &str, count: u64| if vi { vn } else { en }.replace("{n}", &count.to_string());
        let mut parts = Vec::new();
        if let Some(version) = self.rhino_version { parts.push(count("Rhino {n} file", "file Rhino {n}", u64::from(version))); }
        parts.push(count("{n} objects", "{n} vật thể", self.objects as u64));
        if self.solids != 0 { parts.push(count("{n} editable solids or surfaces", "{n} khối/bề mặt sửa được", self.solids as u64)); }
        if self.open_faces != 0 { parts.push(count("{n} solids as open surfaces", "{n} khối mở thành bề mặt chưa kín", self.open_faces)); }
        if self.mesh_only != 0 { parts.push(count("{n} solids only as mesh", "{n} khối chỉ hiện được dạng lưới", self.mesh_only)); }
        if self.subds != 0 { parts.push(count("{n} SubD as smooth mesh", "{n} SubD hiện dạng lưới mịn", self.subds)); }
        for (reason, skipped) in &self.skipped {
            let (en, vn) = match reason.as_str() {
                "annotation" => ("skipped {n} texts and dimensions", "bỏ qua {n} chữ và kích thước"),
                "light" => ("skipped {n} lights", "bỏ qua {n} đèn"),
                "layout" => ("skipped {n} objects on layout pages", "bỏ qua {n} vật thể trên trang layout"),
                "view" => ("skipped {n} layout views and clipping planes", "bỏ qua {n} khung nhìn layout và mặt cắt"),
                "face" => ("skipped {n} faces that could not be converted", "bỏ qua {n} mặt không dựng được"),
                "faces" => ("skipped {n} empty faces", "bỏ qua {n} mặt rỗng"),
                "block" => ("skipped {n} blocks without content", "bỏ qua {n} block rỗng"),
                "unreadable" => ("skipped {n} damaged objects", "bỏ qua {n} vật thể hỏng"),
                _ => ("skipped {n} unsupported objects", "bỏ qua {n} vật thể chưa hỗ trợ"),
            };
            parts.push(count(en, vn, *skipped));
        }
        if self.units_assumed { parts.push(count("the file has no unit, opened as millimetres", "file không ghi đơn vị, mở theo milimét", 0)); }
        if self.damaged { parts.push(count("part of the file is damaged", "một phần file bị hỏng", 0)); }
        parts.join(", ")
    }
}

/// A failed Open or Import in the user's words.
pub fn explain(error: &om9_core::Error, vi: bool) -> String {
    use om9_core::Error;
    match error {
        Error::Canceled => if vi { "Đã hủy" } else { "Canceled" }.to_owned(),
        Error::Budget(_) | Error::Overflow(_) => format!("{} ({error})",
            if vi { "File quá nặng so với bộ nhớ còn trống" } else { "The file needs more memory than is free" }),
        Error::Busy => if vi { "Hãy kết thúc lệnh đang chạy trước" } else { "Finish the running command first" }.to_owned(),
        Error::Permission(_) => if vi { "Layer hiện hành đang khóa" } else { "The current layer is locked" }.to_owned(),
        _ => format!("{} ({error})", if vi { "Không đọc được file, có thể file bị hỏng hoặc rỗng" }
            else { "The file cannot be read; it may be damaged or empty" }),
    }
}

/// Type of a file that File ▸ Open, Import or a drop accepts.
pub fn is_supported(path: &Path) -> bool {
    ForeignKind::of(path).is_some() || path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("om9"))
}

#[cfg(feature = "occt-brep")]
pub(crate) use convert::{ForeignDocument, load, prepare_for_paste};

#[cfg(feature = "occt-brep")]
mod convert {
    use super::*;
    use crate::brep_restore_host::{BoundBrepDocument, ReservedBrepCandidate, grow_batched};
    use crate::session::BrepArchiveCache;
    use om9_core::{
        Error, Result,
        budget::{Limits, Usage, memory::MemoryClass},
        geometry::{Geometry, Mesh, Transform},
        history::Tolerance,
        identity::{DefinitionId, LayerId, LinePatternId, ObjectId},
        model::{Definition, Document, Entity, Group, Layer},
        transaction::{Cancellation, ExternalMemoryReservation, TransactionCoordinator},
    };
    use om9_exchange::scene_import::{SceneObject, SceneShape};
    use std::collections::{BTreeMap, HashMap, HashSet};
    use std::sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}};
    use uuid::Uuid;

    pub(crate) struct ForeignDocument {
        pub bound: BoundBrepDocument,
        /// Archive packets of the converted solids, so that Save needs no
        /// second conversion. `None` when the file has no solids.
        pub cache: Option<Arc<BrepArchiveCache>>,
        pub report: ForeignReport,
    }

    fn physical() -> Option<(u64, u64)> {
        om9_native_owner::physical_memory().map(|sample| (sample.total_bytes, sample.available_bytes))
    }

    /// Shared admission of the conversion threads: one reservation covers the
    /// sum of what they hold.
    struct Ledger<'a> {
        coordinator: &'a TransactionCoordinator,
        held: Usage,
        owner: Mutex<(ExternalMemoryReservation, u64)>,
    }
    impl<'a> Ledger<'a> {
        fn new(coordinator: &'a TransactionCoordinator, held: Usage) -> Result<Self> {
            let owner = coordinator.reserve_external_memory_with_held(MemoryClass::CpuCache, 1, physical(), held)?;
            Ok(Self { coordinator, held, owner: Mutex::new((owner, 0)) })
        }
        fn change(&self, from: u64, to: u64) -> Result<()> {
            let mut owner = self.owner.lock().unwrap_or_else(|e| e.into_inner());
            let total = owner.1.saturating_sub(from).checked_add(to).ok_or(Error::Overflow("file conversion memory"))?;
            if total > owner.0.bytes() {
                let extra = total - owner.0.bytes();
                grow_batched(self.coordinator, &mut owner.0, extra, self.held)?;
            }
            owner.1 = total;
            Ok(())
        }
    }
    struct Share<'a> { ledger: &'a Ledger<'a>, bytes: u64 }
    impl<'a> Share<'a> {
        fn new(ledger: &'a Ledger<'a>) -> Self { Self { ledger, bytes: 0 } }
        fn set(&mut self, bytes: u64) -> Result<()> {
            self.ledger.change(self.bytes, bytes)?;
            self.bytes = bytes;
            Ok(())
        }
    }
    impl Drop for Share<'_> {
        fn drop(&mut self) { let _ = self.ledger.change(self.bytes, 0); }
    }

    struct TemporaryFile(std::path::PathBuf);
    impl Drop for TemporaryFile {
        fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
    }

    /// Read the source into owned geometry. The size of the file bounds the
    /// memory of the native reader; its result is a private temporary file.
    fn read(path: &Path, coordinator: &TransactionCoordinator, held: Usage, share: &mut Share<'_>, cancel: &Cancellation) -> Result<SceneFile> {
        let io = |error: std::io::Error| Error::Io(error.to_string());
        let canceled = || cancel.is_canceled();
        let size = std::fs::metadata(path).map_err(io)?.len();
        match ForeignKind::of(path).ok_or(Error::Unsupported("file type"))? {
            ForeignKind::ThreeDm => {
                let output = TemporaryFile(std::env::temp_dir().join(format!("om9-open-{}.bin", Uuid::new_v4())));
                let total = om9_native_owner::physical_memory_bytes().unwrap_or(4 << 30);
                let memory = size.saturating_mul(16).saturating_add(512 << 20).min(total / 2);
                {
                    let _process = coordinator.reserve_external_memory_with_held(MemoryClass::Kernel, memory, physical(), held)?;
                    crate::three_dm_host::ThreeDmHost::configured()?.read_scene(path, &output.0, memory, cancel)?;
                }
                share.set(std::fs::metadata(&output.0).map_err(io)?.len().saturating_mul(3))?;
                let bytes = std::fs::read(&output.0).map_err(io)?;
                scene_import::decode_native_scene(&bytes, canceled)
            }
            ForeignKind::Obj => {
                share.set(size.saturating_mul(4))?;
                let directory = path.parent().unwrap_or(Path::new("")).to_path_buf();
                scene_import::read_obj(&std::fs::read(path).map_err(io)?, |name| {
                    // Only a file beside the OBJ; the name comes from the file.
                    let name = Path::new(name.trim_matches('"')).file_name()?;
                    let library = directory.join(name);
                    (std::fs::metadata(&library).ok()?.len() <= 16 << 20).then(|| std::fs::read(library).ok()).flatten()
                }, canceled)
            }
            ForeignKind::Stl => {
                share.set(size.saturating_mul(4))?;
                scene_import::read_stl(&std::fs::read(path).map_err(io)?, canceled)
            }
        }
    }

    /// `open` is set for a solid converted face by face, with the faces left out.
    struct Solid { candidate: ReservedBrepCandidate, packet: Vec<u8>, open: Option<u64> }

    fn has_distinct_topology(manifest: &om9_core::brep::topology_mapping::Manifest<'_>, limits: &Limits) -> Result<bool> {
        for group in [manifest.faces, manifest.edges, manifest.vertices] {
            Usage::array::<[u8; 32]>(group.len())?.check(limits)?;
            let mut sorted: Vec<&[u8; 32]> = group.iter().collect();
            sorted.sort_unstable();
            if sorted.windows(2).any(|pair| pair[0] == pair[1]) { return Ok(false); }
        }
        Ok(true)
    }

    /// What became of one solid.
    enum Outcome {
        Solid(Box<Solid>),
        /// Drawable but not storable as a solid, with the faces left out.
        Mesh(Mesh, u64),
    }

    fn fatal(error: &Error) -> bool { matches!(error, Error::Canceled | Error::Budget(_) | Error::Overflow(_)) }

    /// Convert one openNURBS solid: as a whole, else as its faces, else as a
    /// mesh of what could be built. `has_mesh` says that Rhino stored a mesh of
    /// it, which is complete and therefore better than faces with holes.
    fn convert_solid(payload: &[u8], has_mesh: bool, tolerance: f64, coordinator: &TransactionCoordinator, share: &mut Share<'_>, held: Usage,
        limits: &Limits, cancel: &Cancellation) -> Result<Outcome> {
        let check = || if cancel.is_canceled() { Err(Error::Canceled) } else { Ok(()) };
        let sum = |a: u64, b: u64| a.checked_add(b).ok_or(Error::Overflow("solid conversion memory"));
        let mut mesh = None;
        let mut failure = Error::Invalid("solid");
        for by_face in [false, true] {
            check()?;
            let mut admit = |live, pending| { check()?; share.set(sum(live, pending)?) };
            let source = if by_face {
                om9_kernel::brep::faces_from_3dm_source_admitted(payload, tolerance, limits, &mut admit).map(|(source, missing)| (source, Some(missing)))
            } else {
                om9_kernel::brep::from_3dm_source_typed_admitted(payload, tolerance, limits, &mut admit).map(|source| (source, None))
            };
            let result = source.and_then(|(source, open)| if has_mesh && open.is_some_and(|missing| missing != 0) {
                Err(Error::Invalid("solid with missing faces"))
            } else {
                capture_solid(source, open, coordinator, share, held, limits, cancel)
            });
            match result {
                Ok(Outcome::Solid(solid)) => return Ok(Outcome::Solid(solid)),
                Ok(drawn) => { mesh.get_or_insert(drawn); }
                Err(error) if fatal(&error) => return Err(error),
                Err(error) => failure = error,
            }
        }
        mesh.filter(|_| !has_mesh).ok_or(failure)
    }

    /// The topology hint of the display pass is kept as an archive packet: Save
    /// would otherwise need it again.
    fn capture_solid(source: String, open: Option<u64>, coordinator: &TransactionCoordinator, share: &mut Share<'_>, held: Usage,
        limits: &Limits, cancel: &Cancellation) -> Result<Outcome> {
        let check = || if cancel.is_canceled() { Err(Error::Canceled) } else { Ok(()) };
        let sum = |a: u64, b: u64| a.checked_add(b).ok_or(Error::Overflow("solid conversion memory"));
        let source_bytes = source.capacity() as u64;
        let refused = std::cell::RefCell::new(None);
        let angular = om9_kernel::brep::display_angle(&source, om9_kernel::brep::DISPLAY_ANGLE);
        let snapshot = om9_kernel::brep::with_display_deflection(&source, om9_kernel::creation::DEFAULT_DEFLECTION_MM,
            |deflection| om9_kernel::brep::capture_source_topology(&source, deflection, angular, limits, |live, pending| {
                let result = check().and_then(|()| share.set(sum(source_bytes, sum(live, pending)?)?));
                if let Err(error) = &result { *refused.borrow_mut() = Some(error.clone()); }
                result
            }),
            |error| if refused.borrow().is_some() { om9_kernel::brep::MeshRetry::Stop } else { om9_kernel::brep::MeshRetry::of(&error.to_string()) }
        ).map_err(|error| refused.take().unwrap_or_else(|| Error::Io(error.to_string())))?;
        drop(source);
        // An archive finds faces, edges and vertices again by their shape. Twins
        // at one place, such as two unjoined corners, cannot be told apart, so
        // Save would refuse the whole document.
        if !has_distinct_topology(&snapshot.manifest(), limits)? {
            let display = snapshot.brep().display();
            return Ok(Outcome::Mesh(Mesh {
                vertices: display.points.clone(),
                faces: display.triangles.iter().map(|[a, b, c, _]| vec![*a, *b, *c]).collect(),
                normals: Vec::new(), colors: Vec::new(), corner_uvs: Vec::new(),
            }, open.unwrap_or(0)));
        }
        let body = sum(snapshot.manifest_bytes()?, snapshot.brep().storage_usage(limits)?.bytes)?;
        let hint = om9_core::brep::topology_mapping::encode_source_hint(&snapshot.manifest(), limits,
            |live, pending| { check()?; share.set(sum(body, sum(live, pending)?)?) })?;
        let (brep, proof) = snapshot.into_parts();
        drop(proof);
        let base = sum(body, hint.capacity() as u64)?;
        let packet = om9_archive::canonical_brep::encode_packet_with_admission(&brep.canonical_record(), &hint, limits,
            |live, pending| { check()?; share.set(sum(base, sum(live, pending)?)?) })?;
        let bytes = brep.storage_usage(limits)?.bytes.max(1);
        let reservation = coordinator.reserve_external_memory_with_allocated(MemoryClass::CpuCache, bytes, bytes, physical(), held)?;
        share.set(packet.capacity() as u64)?;
        Ok(Outcome::Solid(Box::new(Solid { candidate: ReservedBrepCandidate::new(brep, reservation, coordinator)?, packet, open })))
    }

    type Converted<'a> = Option<(Outcome, Share<'a>)>;

    /// Convert all solids, largest first, on the available processors. A solid
    /// that OCCT refuses is `None`; memory refusal and cancellation stop.
    fn convert_solids<'a>(payloads: &[(&[u8], bool)], tolerance: f64, ledger: &'a Ledger<'a>, cancel: &Cancellation) -> Result<Vec<Converted<'a>>> {
        let mut order: Vec<usize> = (0..payloads.len()).collect();
        order.sort_by_key(|index| std::cmp::Reverse(payloads[*index].0.len()));
        let next = AtomicUsize::new(0);
        let failure = Mutex::new(None);
        let results: Vec<Mutex<Converted<'a>>> = payloads.iter().map(|_| Mutex::new(None)).collect();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(16).min(payloads.len());
        let limits = *ledger.coordinator.limits();
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    if at >= order.len() || cancel.is_canceled() || failure.lock().unwrap_or_else(|e| e.into_inner()).is_some() { return; }
                    let index = order[at];
                    let (payload, has_mesh) = payloads[index];
                    if payload.is_empty() { continue; }
                    let mut share = Share::new(ledger);
                    match convert_solid(payload, has_mesh, tolerance, ledger.coordinator, &mut share, ledger.held, &limits, cancel) {
                        Ok(outcome) => *results[index].lock().unwrap_or_else(|e| e.into_inner()) = Some((outcome, share)),
                        // One solid over the point budget is a damaged or absurd
                        // solid; the account itself running out is not.
                        Err(error) if fatal(&error) =>
                            *failure.lock().unwrap_or_else(|e| e.into_inner()) = Some(error),
                        Err(_) => {}
                    }
                });
            }
        });
        if cancel.is_canceled() { return Err(Error::Canceled); }
        if let Some(error) = failure.into_inner().unwrap_or_else(|e| e.into_inner()) { return Err(error); }
        Ok(results.into_iter().map(|slot| slot.into_inner().unwrap_or_else(|e| e.into_inner())).collect())
    }

    /// A label OM9 accepts: never empty, no control characters, bounded.
    fn label(text: &str, fallback: &str) -> String {
        let clean: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(240).collect();
        let clean = clean.trim();
        if clean.is_empty() { fallback.to_owned() } else { clean.to_owned() }
    }

    struct Builder<'a> {
        document: Document,
        layers: HashMap<Uuid, LayerId>,
        patterns: HashMap<Uuid, LinePatternId>,
        definitions: HashMap<Uuid, DefinitionId>,
        report: ForeignReport,
        limits: &'a Limits,
        packets: Vec<Vec<u8>>,
        shares: Vec<Share<'a>>,
        guards: Vec<ExternalMemoryReservation>,
        sources: Vec<Entity>,
        coordinator: &'a TransactionCoordinator,
        held: Usage,
    }
    impl<'a> Builder<'a> {
        fn skip(&mut self, reason: &str) { *self.report.skipped.entry(reason.to_owned()).or_default() += 1; }

        fn tables(&mut self, scene: &SceneFile) {
            for pattern in &scene.patterns {
                let record = om9_core::exchange::LinePattern { id: LinePatternId::new(), name: label(&pattern.name, "Line pattern"),
                    segments: pattern.segments.iter().map(|(length_mm, segment_type)| om9_core::exchange::LinePatternSegment {
                        length_mm: *length_mm, segment_type: *segment_type }).collect() };
                if record.segments.is_empty() || record.validate(self.limits).is_err() { continue; }
                self.patterns.insert(pattern.id, record.id);
                self.document.exchange.line_patterns.insert(record.id, record);
            }
            if scene.layers.is_empty() { return; }
            self.document.layers.clear();
            self.document.layer_order.clear();
            self.document.current_layer = None;
            for layer in &scene.layers { self.layers.insert(layer.id, LayerId::new()); }
            let parents: HashMap<Uuid, Option<Uuid>> = scene.layers.iter().map(|layer| (layer.id, layer.parent)).collect();
            for layer in &scene.layers {
                // A parent chain that is broken or loops back is dropped.
                let (mut at, mut depth) = (layer.parent, 0);
                while let Some(parent) = at { depth += 1; at = if depth > 30 { break } else { parents.get(&parent).copied().flatten() }; }
                let parent = layer.parent.filter(|_| depth <= 30).and_then(|parent| self.layers.get(&parent).copied());
                let mut value = Layer::new(label(&layer.name, "Layer"), [layer.color[0], layer.color[1], layer.color[2], 255]);
                value.id = self.layers[&layer.id];
                value.parent = parent;
                value.visible = layer.visible;
                value.locked = layer.locked;
                if let Some(pattern) = layer.pattern.and_then(|id| self.patterns.get(&id)) { value.line_pattern = Some(*pattern); }
                if layer.current { self.document.current_layer = Some(value.id); }
                self.document.layer_order.push(value.id);
                self.document.layers.insert(value.id, value);
            }
            // New objects must have a usable layer to go to.
            let usable = |document: &Document, id: LayerId| document.layer_permissions(Some(id), false).is_ok_and(|p| p.visible && p.editable);
            if self.document.current_layer.is_none_or(|id| !usable(&self.document, id)) {
                let free = self.document.layer_order.iter().copied().find(|id| usable(&self.document, *id));
                self.document.current_layer = Some(free.unwrap_or_else(|| {
                    let layer = Layer::new("Default", [0, 0, 0, 255]);
                    let id = layer.id;
                    self.document.layer_order.push(id);
                    self.document.layers.insert(id, layer);
                    id
                }));
            }
        }

        fn entity(&mut self, object: SceneObject, solid: Converted<'a>) -> Result<Option<Entity>> {
            let mut placement = Transform::identity();
            let (geometry, kind) = match object.shape {
                SceneShape::Geometry(geometry) => {
                    let kind = match &geometry {
                        Geometry::Mesh(_) => "Mesh", Geometry::Curve(_) => "Curve", Geometry::Surface(_) => "Surface",
                        Geometry::Point(_) => "Point", Geometry::Cloud(_) => "Point cloud", Geometry::Hatch(_) => "Hatch", _ => "Object",
                    };
                    (geometry, kind)
                }
                SceneShape::SubdMesh(mesh) => { self.report.subds += 1; (Geometry::Mesh(mesh), "SubD") }
                SceneShape::Instance { definition, transform } => {
                    let Some(id) = self.definitions.get(&definition).copied() else { self.skip("block"); return Ok(None); };
                    placement = transform;
                    (Geometry::Instance(id), "Block")
                }
                SceneShape::Solid { mesh, .. } => match (solid, mesh) {
                    (Some((Outcome::Solid(solid), share)), _) => {
                        let solid = *solid;
                        let (source, guard) = solid.candidate.register(self.coordinator, self.held)?;
                        self.guards.push(guard);
                        self.packets.push(solid.packet);
                        // The packet stays charged until the cache is built.
                        self.shares.push(share);
                        self.sources.push(Entity::new("Solid", Geometry::Brep(source.clone()), None));
                        match solid.open {
                            None => self.report.solids += 1,
                            Some(missing) => {
                                self.report.open_faces += 1;
                                if missing != 0 { *self.report.skipped.entry("face".to_owned()).or_default() += missing; }
                            }
                        }
                        (Geometry::Brep(source), "Solid")
                    }
                    (Some((Outcome::Mesh(mesh, missing), _)), _) => {
                        self.report.mesh_only += 1;
                        if missing != 0 { *self.report.skipped.entry("face".to_owned()).or_default() += missing; }
                        (Geometry::Mesh(mesh), "Mesh")
                    }
                    (None, Some(mesh)) => { self.report.mesh_only += 1; (Geometry::Mesh(mesh), "Mesh") }
                    (None, None) => { self.skip("unreadable"); return Ok(None); }
                },
            };
            if placement.validate().is_err() { self.skip("unreadable"); return Ok(None); }
            match geometry.validate(self.limits) {
                Ok(_) => {}
                Err(error @ Error::Budget(_)) => return Err(error),
                Err(_) => { self.skip("unreadable"); return Ok(None); }
            }
            let layer = object.layer.and_then(|id| self.layers.get(&id).copied()).or(self.document.current_layer);
            let mut entity = Entity::new(label(&object.name, kind), geometry, layer);
            entity.placement = placement;
            entity.attributes.hidden = object.hidden;
            entity.attributes.locked = object.locked;
            entity.attributes.color = object.color.map(|c| [c[0], c[1], c[2], 255]);
            if let Some(pattern) = object.pattern.and_then(|id| self.patterns.get(&id)) {
                entity.attributes.line_pattern = Some(*pattern);
                entity.attributes.line_pattern_source = 1;
            }
            if !object.isocurves && matches!(entity.geometry, Geometry::Brep(_)) {
                entity.extensions.insert(om9_core::model::DISPLAY_WIRES_SLOT.into(),
                    om9_core::model::Extension::new(1, r#"{"isocurves":false}"#)?);
            }
            Ok(Some(entity))
        }
    }

    /// Block definitions that end in visible geometry, inner blocks first.
    /// Empty, linked-only and self-containing blocks are left out.
    fn definition_order(scene: &SceneFile, members: &HashMap<Uuid, usize>) -> Vec<usize> {
        fn visit(at: usize, scene: &SceneFile, members: &HashMap<Uuid, usize>, index: &HashMap<Uuid, usize>, state: &mut [u8], order: &mut Vec<usize>, depth: usize) -> bool {
            match state[at] { 2 => return true, 1 | 3 => return false, _ => {} }
            if depth > 30 { return false; }
            state[at] = 1;
            let mut content = false;
            for id in &scene.definitions[at].members {
                let Some(object) = members.get(id) else { continue; };
                content |= match &scene.objects[*object].shape {
                    SceneShape::Instance { definition, .. } => index.get(definition)
                        .is_some_and(|inner| visit(*inner, scene, members, index, state, order, depth + 1)),
                    _ => true,
                };
            }
            state[at] = if content { 2 } else { 3 };
            if content { order.push(at); }
            content
        }
        let index = scene.definitions.iter().enumerate().map(|(at, d)| (d.id, at)).collect();
        let mut state = vec![0; scene.definitions.len()];
        let mut order = Vec::new();
        for at in 0..scene.definitions.len() { visit(at, scene, members, &index, &mut state, &mut order, 0); }
        order
    }

    /// Read `path` into a detached document bound to `coordinator`'s account.
    pub(crate) fn load(path: &Path, coordinator: &TransactionCoordinator, held: Usage, cancel: &Cancellation) -> Result<ForeignDocument> {
        let result = load_inner(path, coordinator, held, cancel);
        if result.is_err() {
            coordinator.prune_orphaned_brep_representations();
            coordinator.prune_orphaned_native_representations();
        }
        result
    }
    fn load_inner(path: &Path, coordinator: &TransactionCoordinator, held: Usage, cancel: &Cancellation) -> Result<ForeignDocument> {
        let check = || if cancel.is_canceled() { Err(Error::Canceled) } else { Ok(()) };
        let limits = *coordinator.limits();
        let ledger = Ledger::new(coordinator, held)?;
        let mut input = Share::new(&ledger);
        let scene = read(path, coordinator, held, &mut input, cancel)?;
        check()?;
        let template = Tolerance::om9_template();
        let tolerance = scene.tolerance_mm.and_then(|absolute| Tolerance::try_new(absolute, template.relative,
            scene.angle_tolerance.unwrap_or(template.angular_rad)).ok());
        // Sewing solids with a very loose or very strict file tolerance fails.
        let sewing = tolerance.as_ref().map_or(template.absolute_mm, |t| t.absolute_mm).clamp(1e-4, 0.01);
        let solids = {
            let payloads: Vec<(&[u8], bool)> = scene.objects.iter().map(|object| match &object.shape {
                SceneShape::Solid { payload, mesh, .. } => (payload.as_slice(), mesh.is_some()), _ => (&[][..], false) }).collect();
            convert_solids(&payloads, sewing, &ledger, cancel)?
        };
        check()?;

        let mut document = Document::with_template_tolerance(label(&path.file_stem().unwrap_or_default().to_string_lossy(), "Untitled"));
        if let Some(tolerance) = tolerance { document.tolerance = Some(tolerance); }
        let mut report = ForeignReport::new(&scene);
        report.skipped = scene.skipped.clone();
        let mut builder = Builder { document, layers: HashMap::new(), patterns: HashMap::new(), definitions: HashMap::new(), report,
            limits: &limits, packets: Vec::new(), shares: Vec::new(), guards: Vec::new(), sources: Vec::new(), coordinator, held };
        builder.tables(&scene);

        let members: HashMap<Uuid, usize> = scene.objects.iter().enumerate().filter(|(_, object)| object.member).map(|(at, object)| (object.id, at)).collect();
        let order = definition_order(&scene, &members);
        // Pasting inserts definitions in identity order, and an inner block has
        // to exist before the block that uses it.
        let mut ids: Vec<DefinitionId> = order.iter().map(|_| DefinitionId::new()).collect();
        ids.sort();
        let mut owner: HashMap<Uuid, usize> = HashMap::new();
        for (slot, at) in order.iter().enumerate() {
            builder.definitions.insert(scene.definitions[*at].id, ids[slot]);
            for id in &scene.definitions[*at].members { owner.entry(*id).or_insert(slot); }
        }
        let names: Vec<String> = order.iter().map(|at| label(&scene.definitions[*at].name, "Block")).collect();
        let mut contents: Vec<Vec<Entity>> = order.iter().map(|_| Vec::new()).collect();
        let mut groups: BTreeMap<i32, Vec<ObjectId>> = BTreeMap::new();
        let group_names = scene.groups.clone();
        for (object, solid) in scene.objects.into_iter().zip(solids) {
            check()?;
            let slot = if object.member { owner.get(&object.id).copied() } else { None };
            // Content of a block that is not placed anywhere is not visible in Rhino either.
            if object.member && slot.is_none() { continue; }
            let list: HashSet<i32> = object.groups.iter().copied().collect();
            let Some(entity) = builder.entity(object, solid)? else { continue; };
            if let Some(slot) = slot { contents[slot].push(entity); continue; }
            for index in list { groups.entry(index).or_default().push(entity.id); }
            builder.report.objects += 1;
            builder.document.entities.insert(entity.id, entity);
        }
        drop(input);
        for ((id, name), members) in ids.into_iter().zip(names).zip(contents) {
            let mut definition = Definition::new(name, members);
            definition.id = id;
            builder.document.definitions.insert(id, definition);
        }
        for (index, members) in groups {
            let group = Group::new(label(group_names.get(&index).map_or("", String::as_str), "Group"), members);
            builder.document.groups.insert(group.id, group);
        }
        let Builder { document, report, packets, shares, guards, sources, .. } = builder;
        if document.entities.is_empty() && report.skipped.values().sum::<u64>() != 0 {
            return Err(Error::Unsupported("file with only texts, lights or damaged objects"));
        }
        check()?;
        let cache = if sources.is_empty() { None } else { Some(archive_cache(sources, &packets, coordinator, held, &limits, cancel)?) };
        drop((packets, shares));
        check()?;
        let bound = BoundBrepDocument::from_registered(document, guards, coordinator, held)?;
        Ok(ForeignDocument { bound, cache, report })
    }

    /// Keep the packets as an archive that holds nothing but the solids.
    fn archive_cache(sources: Vec<Entity>, packets: &[Vec<u8>], coordinator: &TransactionCoordinator, held: Usage, limits: &Limits,
        cancel: &Cancellation) -> Result<Arc<BrepArchiveCache>> {
        let mut document = Document::new("solids");
        document.entities = sources.into_iter().map(|mut entity| { entity.attributes.layer = None; (entity.id, entity) }).collect();
        let account = coordinator.external_memory_account();
        let mut decoded = Vec::with_capacity(packets.len());
        for packet in packets {
            let owner = coordinator.reserve_external_memory_with_held(MemoryClass::CpuCache, 1, physical(), held)?;
            decoded.push(om9_archive::canonical_brep::decode_packet_growing(packet, limits, &account, owner,
                |owner, extra| grow_batched(coordinator, owner, extra, held), || cancel.is_canceled())?);
        }
        let mut owner = coordinator.reserve_external_memory_with_held(MemoryClass::CpuCache, 1, physical(), held)?;
        let bytes = om9_archive::canonical_brep::encode_document_candidate(&document, &decoded, &account, limits, |live, pending| {
            if cancel.is_canceled() { return Err(Error::Canceled); }
            let needed = live.checked_add(pending).ok_or(Error::Overflow("solid archive"))?.max(1);
            if needed > owner.bytes() { let extra = needed - owner.bytes(); grow_batched(coordinator, &mut owner, extra, held)?; }
            Ok(())
        })?;
        drop(decoded);
        let bytes: Arc<[u8]> = bytes.into();
        if bytes.len() as u64 > owner.bytes() { let extra = bytes.len() as u64 - owner.bytes(); grow_batched(coordinator, &mut owner, extra, held)?; }
        owner.set_allocated_bytes(bytes.len() as u64)?;
        crate::session::shared_brep_archive_cache(coordinator, &document, bytes, owner, held)
    }

    /// Fit a loaded file into the open document before it is pasted: a layer
    /// with the same path joins the existing one, and OBJ and STL objects go to
    /// the current layer. A new object cannot be inserted on a locked layer, so
    /// objects of locked layers are locked themselves instead.
    pub(crate) fn prepare_for_paste(source: &mut Document, target: &Document, has_layers: bool) -> Result<()> {
        source.page_unit = target.page_unit;
        source.tolerance = target.tolerance.clone();
        let locked: HashSet<LayerId> = source.layers.keys().copied()
            .filter(|id| source.layer_permissions(Some(*id), false).is_ok_and(|p| !p.editable)).collect();
        let mut matched: HashMap<LayerId, LayerId> = HashMap::new();
        if has_layers {
            let depth = |mut id: LayerId| {
                let mut depth = 0;
                while let Some(parent) = source.layers[&id].parent { depth += 1; id = parent; }
                depth
            };
            let mut order = source.layer_order.clone();
            order.sort_by_key(|id| depth(*id));
            for id in order {
                let layer = &source.layers[&id];
                // Under a parent that is new here, this layer is new too.
                let Some(parent) = layer.parent.map_or(Some(None), |parent| matched.get(&parent).map(|id| Some(*id))) else { continue; };
                let found = target.layers.values().find(|other| other.parent == parent && other.name.eq_ignore_ascii_case(&layer.name)
                    && target.layer_permissions(Some(other.id), false).is_ok_and(|p| p.editable));
                if let Some(found) = found { matched.insert(id, found.id); }
            }
        } else if let (Some(own), Some(current)) = (source.current_layer, target.current_layer) {
            if !target.layer_permissions(Some(current), false)?.editable { return Err(Error::Permission("locked current layer")); }
            matched.insert(own, current);
        }
        for layer in source.layers.values_mut() { layer.locked = false; }
        for (own, other) in &matched {
            let other = &target.layers[other];
            let (id, parent) = (*own, source.layers[own].parent);
            let mut value = other.clone();
            value.id = id;
            value.parent = parent;
            value.revision = 1;
            if let Some(pattern) = value.line_pattern { source.exchange.line_patterns.insert(pattern, target.exchange.line_patterns[&pattern].clone()); }
            if let Some(material) = value.material { source.exchange.materials.insert(material, target.exchange.materials[&material].clone()); }
            source.layers.insert(id, value);
        }
        let lock = |entity: &mut Entity| if entity.attributes.layer.is_some_and(|id| locked.contains(&id)) { entity.attributes.locked = true; };
        source.entities.values_mut().for_each(lock);
        source.definitions.values_mut().flat_map(|definition| &mut definition.members).for_each(lock);
        Ok(())
    }
}
