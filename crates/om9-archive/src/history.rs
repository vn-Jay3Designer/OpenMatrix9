// SPDX-License-Identifier: LGPL-2.1-or-later
//! Undo/Redo steps stored behind a normal OM9 archive.
//!
//! The archive bytes stay exactly what a save without history writes. A file
//! with history has compressed step segments, an index and a fixed footer
//! after them. Opening reads only the archive and the small index; a segment
//! is read when that step is needed. Each segment holds what differs between
//! two neighbouring document states, so a step costs what it changed.
use om9_core::{
    Error, Result,
    brep::CanonicalBrep,
    budget::Limits,
    exchange::ExchangeMetadata,
    geometry::{Geometry, NativeBrepSource, Unit},
    history::{HistoryGraph, Tolerance},
    identity::*,
    model::{Definition, Document, Entity, Feature, Group, Layer},
    resource::Resource,
    result::PublishedResult,
    retained::{ImportNamespace, RetainedSource},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::File, io::{Read, Seek, SeekFrom, Write}, path::Path, sync::Arc};

const MAGIC: &[u8; 8] = b"OM9HIST\x01";
/// index length, tail length without footer, index digest, magic.
const FOOTER: u64 = 8 + 8 + 32 + 8;
const MAX_INDEX: u64 = 16 * 1024 * 1024;

fn io(error: std::io::Error) -> Error { Error::Io(error.to_string()) }

/// Per-file limits. Older steps are left out when either one is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistorySettings { pub max_steps: u32, pub max_megabytes: u32 }
impl Default for HistorySettings {
    fn default() -> Self { Self { max_steps: 50, max_megabytes: 200 } }
}
impl HistorySettings {
    pub fn max_bytes(self) -> u64 { u64::from(self.max_megabytes) * 1024 * 1024 }
}

/// One stored step. `offset` counts from the end of the normal archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub id: TransactionId,
    pub label: String,
    pub offset: u64,
    pub length: u64,
    pub raw_length: u64,
    pub sha256: [u8; 32],
}

/// Steps around the saved state, nearest first in both directions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryIndex {
    pub settings: HistorySettings,
    pub undo: Vec<Segment>,
    pub redo: Vec<Segment>,
}

struct Footer { archive: u64, index: u64, tail: u64, digest: [u8; 32] }

fn read_footer(file: &mut File, size: u64) -> Result<Option<Footer>> {
    if size < FOOTER { return Ok(None); }
    file.seek(SeekFrom::Start(size - FOOTER)).map_err(io)?;
    let mut raw = [0u8; FOOTER as usize];
    file.read_exact(&mut raw).map_err(io)?;
    file.seek(SeekFrom::Start(0)).map_err(io)?;
    if &raw[48..] != MAGIC { return Ok(None); }
    let number = |at: usize| u64::from_le_bytes(raw[at..at + 8].try_into().expect("footer field"));
    let (index, tail) = (number(0), number(8));
    let archive = tail.checked_add(FOOTER).and_then(|extra| size.checked_sub(extra))
        .filter(|_| index <= tail && index <= MAX_INDEX).ok_or(Error::Invalid("history footer"))?;
    Ok(Some(Footer { archive, index, tail, digest: raw[16..48].try_into().expect("footer digest") }))
}

/// Length of the normal archive inside an open file. The position is reset to
/// the start. A file without history returns its whole size.
pub fn archive_length(file: &mut File, size: u64) -> Result<u64> {
    Ok(read_footer(file, size)?.map_or(size, |footer| footer.archive))
}

/// Read only the index. `None` means the file was saved without history.
pub fn read_index(path: &Path) -> Result<Option<(HistoryIndex, u64)>> {
    let mut file = File::open(path).map_err(io)?;
    let size = file.metadata().map_err(io)?.len();
    let Some(footer) = read_footer(&mut file, size)? else { return Ok(None); };
    file.seek(SeekFrom::Start(footer.archive + footer.tail - footer.index)).map_err(io)?;
    let mut bytes = vec![0u8; footer.index as usize];
    file.read_exact(&mut bytes).map_err(io)?;
    if <[u8; 32]>::from(Sha256::digest(&bytes)) != footer.digest { return Err(Error::Invalid("history index checksum")); }
    let index: HistoryIndex = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid("history index"))?;
    let segments = footer.tail - footer.index;
    if index.undo.iter().chain(&index.redo).any(|segment| segment.offset.checked_add(segment.length).is_none_or(|end| end > segments)) {
        return Err(Error::Invalid("history segment range"));
    }
    Ok(Some((index, footer.archive)))
}

/// Read one stored segment as it is on disk, after checking its digest.
pub fn read_segment(path: &Path, archive: u64, segment: &Segment, limits: &Limits) -> Result<Vec<u8>> {
    if segment.length > limits.max_bytes { return Err(Error::Budget("history segment")); }
    let mut file = File::open(path).map_err(io)?;
    file.seek(SeekFrom::Start(archive.checked_add(segment.offset).ok_or(Error::Overflow("history segment"))?)).map_err(io)?;
    let length = usize::try_from(segment.length).map_err(|_| Error::Overflow("history segment"))?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| Error::Budget("history segment"))?;
    file.take(segment.length).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() != length || <[u8; 32]>::from(Sha256::digest(&bytes)) != segment.sha256 {
        return Err(Error::Stale("history file changed"));
    }
    Ok(bytes)
}

/// Segments and index of a file being written.
pub struct HistoryTail { bytes: Vec<u8>, index: HistoryIndex }
impl HistoryTail {
    pub fn new(settings: HistorySettings) -> Self {
        Self { bytes: Vec::new(), index: HistoryIndex { settings, undo: Vec::new(), redo: Vec::new() } }
    }
    pub fn steps(&self) -> usize { self.index.undo.len() + self.index.redo.len() }
    pub fn allocated_bytes(&self) -> u64 { self.bytes.capacity() as u64 }
    /// Add a step. `false` means a limit of this file is reached and nothing
    /// was added.
    pub fn push(&mut self, redo: bool, step: &EncodedStep) -> Result<bool> {
        let next = self.bytes.len() as u64 + step.bytes.len() as u64;
        if self.steps() as u64 >= u64::from(self.index.settings.max_steps) || next > self.index.settings.max_bytes() { return Ok(false); }
        self.bytes.try_reserve(step.bytes.len()).map_err(|_| Error::Budget("history steps"))?;
        let segment = Segment { id: step.id, label: step.label.clone(), offset: self.bytes.len() as u64,
            length: step.bytes.len() as u64, raw_length: step.raw_length, sha256: step.sha256 };
        self.bytes.extend_from_slice(&step.bytes);
        if redo { self.index.redo.push(segment); } else { self.index.undo.push(segment); }
        Ok(true)
    }
    /// Close the tail. The bytes go directly after a complete archive.
    pub fn finish(mut self) -> Result<(Vec<u8>, HistoryIndex)> {
        let index = serde_json::to_vec(&self.index).map_err(|error| Error::Io(error.to_string()))?;
        if index.len() as u64 > MAX_INDEX { return Err(Error::Budget("history index")); }
        let tail = (self.bytes.len() + index.len()) as u64;
        self.bytes.try_reserve_exact(index.len() + FOOTER as usize).map_err(|_| Error::Budget("history index"))?;
        self.bytes.extend_from_slice(&index);
        self.bytes.extend_from_slice(&(index.len() as u64).to_le_bytes());
        self.bytes.extend_from_slice(&tail.to_le_bytes());
        self.bytes.extend_from_slice(&Sha256::digest(&index));
        self.bytes.extend_from_slice(MAGIC);
        Ok((self.bytes, self.index))
    }
}

/// A compressed step, ready to be written or copied from an older file.
pub struct EncodedStep { id: TransactionId, label: String, bytes: Vec<u8>, raw_length: u64, sha256: [u8; 32] }
impl EncodedStep {
    pub fn copied(segment: &Segment, bytes: Vec<u8>) -> Self {
        Self { id: segment.id, label: segment.label.clone(), bytes, raw_length: segment.raw_length, sha256: segment.sha256 }
    }
    pub fn len(&self) -> usize { self.bytes.len() }
    pub fn is_empty(&self) -> bool { self.bytes.is_empty() }
}

#[derive(Serialize, Deserialize)]
#[serde(bound(deserialize = "K: DeserializeOwned, V: DeserializeOwned"), deny_unknown_fields)]
struct MapPatch<K, V> { set: Vec<(K, V)>, removed: Vec<K> }
impl<K: Ord + Copy, V> MapPatch<K, V> {
    fn between<T>(near: &BTreeMap<K, T>, far: &BTreeMap<K, T>, same: impl Fn(&T, &T) -> bool, store: impl Fn(&K, Option<&T>, &T) -> V) -> Self {
        Self {
            set: far.iter().filter(|(key, value)| near.get(key).is_none_or(|old| !same(old, value)))
                .map(|(key, value)| (*key, store(key, near.get(key), value))).collect(),
            removed: near.keys().filter(|key| !far.contains_key(key)).copied().collect(),
        }
    }
    fn apply<T>(self, map: &mut BTreeMap<K, T>, mut load: impl FnMut(&K, Option<&T>, V) -> Result<T>) -> Result<()> {
        for key in self.removed { map.remove(&key); }
        for (key, value) in self.set {
            let value = load(&key, map.get(&key), value)?;
            map.insert(key, value);
        }
        Ok(())
    }
}
type Plain<K, V> = MapPatch<K, V>;
fn plain<K: Ord + Copy, V: Clone + PartialEq>(near: &BTreeMap<K, V>, far: &BTreeMap<K, V>) -> Plain<K, V> {
    MapPatch::between(near, far, |a, b| a == b, |_, _, value| value.clone())
}

/// Where a step's geometry comes from.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
enum Shape {
    /// Written with the object itself.
    Inline,
    /// Unchanged: taken from the same object in the neighbouring state.
    Keep,
    /// An exact solid, found in the neighbouring state or the step's sources.
    Brep([u8; 32]),
    Native([u8; 32], u32),
}
fn shape_of(geometry: &Geometry) -> Shape {
    match geometry {
        Geometry::Brep(source) => Shape::Brep(source.canonical_fingerprints().1),
        Geometry::NativeBrep(source) => Shape::Native(Sha256::digest(source.payload()).into(), source.crc()),
        _ => Shape::Inline,
    }
}
fn same_geometry(a: &Geometry, b: &Geometry) -> bool {
    match (a, b) {
        (Geometry::Brep(a), Geometry::Brep(b)) => a.canonical_fingerprints() == b.canonical_fingerprints(),
        (Geometry::NativeBrep(a), Geometry::NativeBrep(b)) => a.crc() == b.crc()
            && (Arc::ptr_eq(&a.payload, &b.payload) || a.payload() == b.payload()),
        (a, b) => a == b,
    }
}
fn placeholder() -> Geometry { Geometry::Point([0.; 3]) }
fn with_geometry(entity: &Entity, geometry: Geometry) -> Entity {
    Entity { id: entity.id, label: entity.label.clone(), generation: entity.generation, geometry_revision: entity.geometry_revision,
        attributes_revision: entity.attributes_revision, creation_order: entity.creation_order, geometry,
        placement: entity.placement, attributes: entity.attributes.clone(), extensions: entity.extensions.clone() }
}
fn same_entity(a: &Entity, b: &Entity) -> bool {
    a.id == b.id && a.label == b.label && a.generation == b.generation && a.geometry_revision == b.geometry_revision
        && a.attributes_revision == b.attributes_revision && a.creation_order == b.creation_order && a.placement == b.placement
        && a.attributes == b.attributes && a.extensions == b.extensions && same_geometry(&a.geometry, &b.geometry)
}
fn same_definition(a: &Definition, b: &Definition) -> bool {
    a.id == b.id && a.label == b.label && a.revision == b.revision && a.members.len() == b.members.len()
        && a.members.iter().zip(&b.members).all(|(a, b)| same_entity(a, b))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntityPatch { shape: Shape, entity: Entity }
fn store_entity(near: Option<&Entity>, entity: &Entity) -> EntityPatch {
    if near.is_some_and(|near| same_geometry(&near.geometry, &entity.geometry)) {
        return EntityPatch { shape: Shape::Keep, entity: with_geometry(entity, placeholder()) };
    }
    match shape_of(&entity.geometry) {
        Shape::Inline => EntityPatch { shape: Shape::Inline, entity: entity.clone() },
        shape => EntityPatch { shape, entity: with_geometry(entity, placeholder()) },
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DefinitionPatch { id: DefinitionId, label: String, revision: u64, members: Vec<EntityPatch> }
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultPatch { shape: Shape, result: PublishedResult }

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    document: DocumentId,
    /// Session the stamps below were written in.
    epoch: u64, session_generation: u64, owner_session: SessionId,
    revision: u64, context_revision: u64,
    page_unit: Unit, tolerance: Option<Tolerance>, current_layer: Option<LayerId>, layer_order: Vec<LayerId>,
    layers: Plain<LayerId, Layer>,
    entities: MapPatch<ObjectId, EntityPatch>,
    definitions: MapPatch<DefinitionId, DefinitionPatch>,
    results: MapPatch<ObjectId, ResultPatch>,
    resources: Plain<ResourceId, Resource>,
    retained_sources: Plain<SourceId, RetainedSource>,
    import_namespaces: Plain<ImportNamespaceId, ImportNamespace>,
    groups: Plain<GroupId, Group>,
    features: Plain<FeatureId, Feature>,
    /// Absent when unchanged.
    history: Option<HistoryGraph>,
    exchange: Option<ExchangeMetadata>,
}
impl Patch {
    fn between(near: &Document, far: &Document) -> Result<Self> {
        if near.id != far.id || near.owner_session != far.owner_session || near.session_generation != far.session_generation || near.epoch != far.epoch {
            return Err(Error::Invalid("history step documents"));
        }
        Ok(Self {
            document: far.id, epoch: far.epoch, session_generation: far.session_generation, owner_session: far.owner_session,
            revision: far.revision, context_revision: far.context_revision, page_unit: far.page_unit, tolerance: far.tolerance.clone(),
            current_layer: far.current_layer, layer_order: far.layer_order.clone(),
            layers: plain(&near.layers, &far.layers),
            entities: MapPatch::between(&near.entities, &far.entities, same_entity, |_, near, far| store_entity(near, far)),
            definitions: MapPatch::between(&near.definitions, &far.definitions, same_definition, |_, near, far| DefinitionPatch {
                id: far.id, label: far.label.clone(), revision: far.revision,
                members: far.members.iter().map(|member| store_entity(
                    near.and_then(|near| near.members.iter().find(|old| old.id == member.id)), member)).collect(),
            }),
            results: MapPatch::between(&near.results, &far.results, |a, b| a == b, |_, near, far| {
                let shape = if near.is_some_and(|near| same_geometry(&near.geometry_snapshot, &far.geometry_snapshot)) { Shape::Keep }
                    else { shape_of(&far.geometry_snapshot) };
                let mut result = far.clone();
                if shape != Shape::Inline { result.geometry_snapshot = placeholder(); }
                ResultPatch { shape, result }
            }),
            resources: plain(&near.resources, &far.resources),
            retained_sources: plain(&near.retained_sources, &far.retained_sources),
            import_namespaces: plain(&near.import_namespaces, &far.import_namespaces),
            groups: plain(&near.groups, &far.groups),
            features: plain(&near.features, &far.features),
            history: (near.history != far.history).then(|| far.history.clone()),
            exchange: (near.exchange != far.exchange).then(|| far.exchange.clone()),
        })
    }

    fn apply(self, live: &Document, sources: &Sources) -> Result<Document> {
        if live.id != self.document { return Err(Error::Stale("history step document")); }
        let mut next = live.clone();
        let old = (self.epoch, self.session_generation, self.owner_session);
        let session = (live.epoch, live.session_generation, live.owner_session);
        // The file was opened as a new session. Stamps written in the old one
        // keep their revisions, so a stale stamp stays stale.
        let renew = |stamp: &mut SourceStamp| {
            if (stamp.document_epoch, stamp.session_generation, stamp.owner_session) == old {
                (stamp.document_epoch, stamp.session_generation, stamp.owner_session) = session;
            }
        };
        next.revision = self.revision;
        next.context_revision = self.context_revision;
        next.page_unit = self.page_unit;
        next.tolerance = self.tolerance;
        next.current_layer = self.current_layer;
        next.layer_order = self.layer_order;
        self.layers.apply(&mut next.layers, |_, _, value| Ok(value))?;
        self.entities.apply(&mut next.entities, |_, near, patch| sources.entity(near, patch))?;
        self.definitions.apply(&mut next.definitions, |_, near, patch| Ok(Definition {
            id: patch.id, label: patch.label, revision: patch.revision,
            members: patch.members.into_iter().map(|member| sources.entity(
                near.and_then(|near| near.members.iter().find(|old| old.id == member.entity.id)), member)).collect::<Result<_>>()?,
        }))?;
        self.results.apply(&mut next.results, |_, near, patch| {
            let mut result = patch.result;
            if patch.shape != Shape::Inline {
                result.geometry_snapshot = sources.geometry(patch.shape, near.map(|near| &near.geometry_snapshot))?;
            }
            for stamp in &mut result.source_stamps { renew(stamp); }
            Ok(result)
        })?;
        self.resources.apply(&mut next.resources, |_, _, value| Ok(value))?;
        self.retained_sources.apply(&mut next.retained_sources, |_, _, value| Ok(value))?;
        self.import_namespaces.apply(&mut next.import_namespaces, |_, _, value| Ok(value))?;
        self.groups.apply(&mut next.groups, |_, _, value| Ok(value))?;
        self.features.apply(&mut next.features, |_, _, value| Ok(value))?;
        if let Some(mut history) = self.history {
            for recipe in history.recipes.values_mut() { for binding in &mut recipe.inputs { renew(&mut binding.source); } }
            next.history = history;
        }
        if let Some(exchange) = self.exchange { next.exchange = exchange; }
        Ok(next)
    }
}

/// Exact solids a step can refer to, by content.
#[derive(Default)]
struct Sources { breps: BTreeMap<[u8; 32], CanonicalBrep>, natives: BTreeMap<([u8; 32], u32), NativeBrepSource> }
fn geometries(document: &Document) -> impl Iterator<Item = &Geometry> {
    document.entities.values().chain(document.definitions.values().flat_map(|definition| &definition.members)).map(|entity| &entity.geometry)
        .chain(document.results.values().map(|result| &result.geometry_snapshot))
}
impl Sources {
    fn add(&mut self, document: &Document) {
        for geometry in geometries(document) {
            match geometry {
                Geometry::Brep(source) => { self.breps.entry(source.canonical_fingerprints().1).or_insert_with(|| source.clone()); }
                Geometry::NativeBrep(source) => {
                    self.natives.entry((Sha256::digest(source.payload()).into(), source.crc())).or_insert_with(|| source.clone());
                }
                _ => {}
            }
        }
    }
    fn geometry(&self, shape: Shape, near: Option<&Geometry>) -> Result<Geometry> {
        match shape {
            Shape::Inline => Err(Error::Invalid("history step geometry")),
            Shape::Keep => near.cloned().ok_or(Error::Missing("history step object")),
            Shape::Brep(binding) => self.breps.get(&binding).cloned().map(Geometry::Brep).ok_or(Error::Missing("history step solid")),
            Shape::Native(digest, crc) => self.natives.get(&(digest, crc)).cloned().map(Geometry::NativeBrep).ok_or(Error::Missing("history step solid")),
        }
    }
    fn entity(&self, near: Option<&Entity>, patch: EntityPatch) -> Result<Entity> {
        let mut entity = patch.entity;
        if patch.shape != Shape::Inline { entity.geometry = self.geometry(patch.shape, near.map(|near| &near.geometry))?; }
        Ok(entity)
    }
}

/// Exact solids present in `far` but not in `near`, one object for each. They
/// travel as a normal archive so that reading them back is verified the same
/// way as opening a file. `None` when the step adds no solid.
pub fn step_sources(near: &Document, far: &Document) -> Option<Document> {
    let mut known = std::collections::BTreeSet::new();
    let kept: std::collections::BTreeSet<_> = geometries(near).filter_map(|geometry| match geometry {
        Geometry::NativeBrep(source) => Some(Arc::as_ptr(&source.payload)), _ => None }).collect();
    for geometry in geometries(near) { if let Geometry::Brep(source) = geometry { known.insert(Shape::Brep(source.canonical_fingerprints().1)); } }
    let mut carrier: Option<Document> = None;
    for geometry in geometries(far) {
        let shape = match geometry {
            Geometry::Brep(source) => Shape::Brep(source.canonical_fingerprints().1),
            Geometry::NativeBrep(source) if !kept.contains(&Arc::as_ptr(&source.payload)) => shape_of(geometry),
            _ => continue,
        };
        if !known.insert(shape) { continue; }
        let entity = Entity::new("source", geometry.clone(), None);
        let document = carrier.get_or_insert_with(|| {
            let mut document = Document::new("history sources");
            document.page_unit = far.page_unit;
            document.tolerance = far.tolerance.clone();
            document
        });
        document.entities.insert(entity.id, entity);
    }
    carrier
}

struct Counted<W> { inner: W, bytes: u64 }
impl<W: Write> Write for Counted<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let count = self.inner.write(bytes)?;
        self.bytes += count as u64;
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> { self.inner.flush() }
}

/// Encode the change from `near` to `far`. `sources` is the encoded archive of
/// `step_sources`, or empty.
pub fn encode_step(id: TransactionId, label: &str, near: &Document, far: &Document, sources: &[u8]) -> Result<EncodedStep> {
    let patch = Patch::between(near, far)?;
    // Fast compression: a save must not wait for a few percent of file size.
    let zip = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut out = Counted { inner: std::io::BufWriter::with_capacity(64 * 1024, zip), bytes: 0 };
    out.write_all(&(sources.len() as u64).to_le_bytes()).map_err(io)?;
    out.write_all(sources).map_err(io)?;
    out.write_all(&(patch.resources.set.len() as u64).to_le_bytes()).map_err(io)?;
    for (_, resource) in &patch.resources.set {
        out.write_all(&resource.byte_length().to_le_bytes()).map_err(io)?;
        out.write_all(resource.payload()?).map_err(io)?;
    }
    serde_json::to_writer(&mut out, &patch).map_err(|error| Error::Io(error.to_string()))?;
    let raw_length = out.bytes;
    let bytes = out.inner.into_inner().map_err(|error| Error::Io(error.to_string()))?.finish().map_err(io)?;
    let sha256 = Sha256::digest(&bytes).into();
    Ok(EncodedStep { id, label: label.to_owned(), bytes, raw_length, sha256 })
}

/// A decoded step. Restore `sources` first when it is not empty.
pub struct DecodedStep { sources: Vec<u8>, patch: Patch }
impl DecodedStep {
    pub fn decode(bytes: &[u8], raw_length: u64, limits: &Limits) -> Result<Self> {
        if raw_length > limits.max_bytes { return Err(Error::Budget("history step")); }
        let mut raw = Vec::new();
        raw.try_reserve_exact(usize::try_from(raw_length).map_err(|_| Error::Overflow("history step"))?).map_err(|_| Error::Budget("history step"))?;
        flate2::read::ZlibDecoder::new(bytes).take(raw_length.saturating_add(1)).read_to_end(&mut raw).map_err(io)?;
        if raw.len() as u64 != raw_length { return Err(Error::Invalid("history step length")); }
        let mut rest = raw.as_slice();
        fn block<'a>(rest: &mut &'a [u8], length: u64) -> Result<&'a [u8]> {
            let (block, tail) = usize::try_from(length).ok().and_then(|length| rest.split_at_checked(length)).ok_or(Error::Invalid("history step"))?;
            *rest = tail;
            Ok(block)
        }
        fn number(rest: &mut &[u8]) -> Result<u64> { Ok(u64::from_le_bytes(block(rest, 8)?.try_into().expect("eight bytes"))) }
        let length = number(&mut rest)?;
        let sources = block(&mut rest, length)?.to_vec();
        let count = number(&mut rest)?;
        if count > limits.max_nodes { return Err(Error::Budget("history step resources")); }
        let mut payloads = Vec::new();
        for _ in 0..count { let length = number(&mut rest)?; payloads.push(block(&mut rest, length)?); }
        crate::admit_json(rest, limits)?;
        let mut patch: Patch = serde_json::from_slice(rest).map_err(|_| Error::Invalid("history step"))?;
        if patch.resources.set.len() != payloads.len() { return Err(Error::Invalid("history step resources")); }
        for ((_, resource), payload) in patch.resources.set.iter_mut().zip(payloads) { resource.attach_payload(payload, limits)?; }
        Ok(Self { sources, patch })
    }
    pub fn sources(&self) -> &[u8] { &self.sources }
    /// Build the far state from the live neighbour. Solids that did not change
    /// share the live document's storage and keep their display.
    pub fn apply(self, live: &Document, restored: Option<&Document>, limits: &Limits) -> Result<Document> {
        let mut sources = Sources::default();
        let refers = |shape: &Shape| matches!(shape, Shape::Brep(_) | Shape::Native(..));
        if self.patch.entities.set.iter().any(|(_, patch)| refers(&patch.shape)) || self.patch.results.set.iter().any(|(_, patch)| refers(&patch.shape))
            || self.patch.definitions.set.iter().any(|(_, patch)| patch.members.iter().any(|member| refers(&member.shape))) {
            sources.add(live);
            if let Some(restored) = restored { sources.add(restored); }
        }
        let next = self.patch.apply(live, &sources)?;
        next.validate(limits)?;
        Ok(next)
    }
}

/// Content mark of the state a stored chain starts from. It ignores data that
/// a save writes itself (resources, document revision and session).
pub fn state_mark(document: &Document) -> Result<[u8; 32]> {
    struct Sink(Sha256);
    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> { self.0.update(bytes); Ok(bytes.len()) }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let mut sink = Sink(Sha256::new());
    for entity in document.entities.values() {
        sink.0.update(entity.id.0.as_bytes());
        for revision in [entity.generation, entity.geometry_revision, entity.attributes_revision] { sink.0.update(revision.to_le_bytes()); }
    }
    for definition in document.definitions.values() {
        sink.0.update(definition.id.0.as_bytes());
        sink.0.update(definition.revision.to_le_bytes());
    }
    for id in document.results.keys() { sink.0.update(id.0.as_bytes()); }
    serde_json::to_writer(&mut sink, &(document.page_unit, &document.tolerance, &document.current_layer, &document.layer_order,
        document.layers.values().collect::<Vec<_>>(), document.groups.values().collect::<Vec<_>>(),
        document.features.values().collect::<Vec<_>>())).map_err(|error| Error::Io(error.to_string()))?;
    Ok(sink.0.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use om9_core::{geometry::Mesh, resource::ResourceKind};

    fn point(x: f64) -> Entity { Entity::new("p", Geometry::Point([x, 0.1 + 0.2, 0.]), None) }

    #[test]
    fn a_step_restores_the_exact_far_state_in_a_new_session() {
        let limits = Limits::default();
        let mut near = Document::new("near");
        let (kept, changed, removed) = (point(1.), point(2.), point(3.));
        for entity in [&kept, &changed, &removed] { near.entities.insert(entity.id, entity.clone()); }
        let mut far = near.clone();
        far.revision += 3;
        far.entities.remove(&removed.id);
        far.entities.get_mut(&changed.id).unwrap().geometry = Geometry::Mesh(Mesh {
            vertices: vec![[0.1, 0.2, 0.3], [1. / 3., 0., 0.], [0., 1e-17, 0.]], faces: vec![vec![0, 1, 2]], normals: vec![], colors: vec![], corner_uvs: vec![] });
        far.entities.get_mut(&kept.id).unwrap().label = "renamed".into();
        let resource = Resource::from_bytes("notes", ResourceKind::OpaqueBinary, b"payload", &limits).unwrap();
        far.resources.insert(resource.id, resource);
        assert!(step_sources(&near, &far).is_none());
        let step = encode_step(TransactionId::new(), "Edit", &near, &far, &[]).unwrap();

        let mut live = near.clone();
        live.renew_session(&limits).unwrap();
        let decoded = DecodedStep::decode(&step.bytes, step.raw_length, &limits).unwrap();
        let restored = decoded.apply(&live, None, &limits).unwrap();
        let mut expected = far.clone();
        (expected.epoch, expected.session_generation, expected.owner_session) = (live.epoch, live.session_generation, live.owner_session);
        assert_eq!(restored, expected);
        assert!(matches!(DecodedStep::decode(&step.bytes, step.raw_length - 1, &limits), Err(Error::Invalid(_))));
    }

    #[test]
    fn a_file_with_history_opens_as_the_same_archive_and_reports_damage() {
        let limits = Limits::default();
        let mut near = Document::new("near");
        let entity = point(1.);
        near.entities.insert(entity.id, entity);
        let far = { let mut far = near.clone(); let entity = point(2.); far.entities.insert(entity.id, entity); far };
        let step = encode_step(TransactionId::new(), "Point", &near, &far, &[]).unwrap();
        let mut tail = HistoryTail::new(HistorySettings { max_steps: 2, max_megabytes: 1 });
        assert!(tail.push(false, &step).unwrap() && tail.push(true, &step).unwrap());
        assert!(!tail.push(false, &step).unwrap());
        let (bytes, index) = tail.finish().unwrap();
        let path = std::env::temp_dir().join(format!("om9-history-tail-{}.om9", uuid::Uuid::new_v4()));
        let archive = crate::Archive::encode(&near, &limits).unwrap();
        std::fs::write(&path, &archive).unwrap();
        assert!(read_index(&path).unwrap().is_none());
        let mut whole = archive.clone();
        whole.extend_from_slice(&bytes);
        std::fs::write(&path, &whole).unwrap();
        assert_eq!(crate::Archive::open(&path, &limits).unwrap(), near);
        let (read, length) = read_index(&path).unwrap().unwrap();
        assert_eq!((read, length), (index.clone(), archive.len() as u64));
        assert_eq!(read_segment(&path, length, &index.redo[0], &limits).unwrap(), step.bytes);
        whole[archive.len() + 5] ^= 1;
        std::fs::write(&path, &whole).unwrap();
        assert!(matches!(read_segment(&path, length, &index.undo[0], &limits), Err(Error::Stale(_))));
        assert_eq!(crate::Archive::open(&path, &limits).unwrap(), near);
        std::fs::remove_file(path).unwrap();
    }
}
