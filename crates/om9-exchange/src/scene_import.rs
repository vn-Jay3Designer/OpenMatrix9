// SPDX-License-Identifier: LGPL-2.1-or-later
//! Tolerant readers for File > Open / Import: Rhino 3DM of any version (through
//! the native scene reader), OBJ and STL.
//!
//! All three produce one [`SceneFile`] in millimetres. The strict importer in
//! `imported` keeps every record of a Rhino 5 archive so that it can be written
//! back; this one shows what can be shown and counts what it leaves out.

use om9_core::{
    Error, Result,
    geometry::{Cloud, Curve, Geometry, Mesh, Transform},
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

/// One object, before OM9 identities are assigned.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneObject {
    pub id: Uuid,
    pub name: String,
    pub layer: Option<Uuid>,
    pub hidden: bool,
    pub locked: bool,
    pub color: Option<[u8; 4]>,
    pub groups: Vec<i32>,
    pub pattern: Option<Uuid>,
    /// Part of a block definition, not of the model itself.
    pub member: bool,
    /// Rhino's "Show surface isocurve" of the object.
    pub isocurves: bool,
    pub shape: SceneShape,
}
#[derive(Debug, Clone, PartialEq)]
pub enum SceneShape {
    Geometry(Geometry),
    /// A smooth SubD surface shown as a dense mesh.
    SubdMesh(Mesh),
    /// An openNURBS solid payload, with the render mesh saved in the file.
    /// The mesh is shown when the solid cannot be converted.
    Solid { payload: Vec<u8>, mesh: Option<Mesh> },
    Instance { definition: Uuid, transform: Transform },
}
#[derive(Debug, Clone, PartialEq)]
pub struct SceneLayer {
    pub id: Uuid,
    pub parent: Option<Uuid>,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub color: [u8; 4],
    pub pattern: Option<Uuid>,
    pub current: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct SceneDefinition {
    pub id: Uuid,
    pub name: String,
    pub members: Vec<Uuid>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct ScenePattern {
    pub id: Uuid,
    pub name: String,
    /// Length in millimetres and kind: 1 = line, 2 = space.
    pub segments: Vec<(f64, u32)>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct SceneFile {
    /// Rhino archive version (1..8); `None` for OBJ and STL.
    pub rhino_version: Option<u32>,
    pub millimeters_per_unit: f64,
    pub units_known: bool,
    pub tolerance_mm: Option<f64>,
    pub angle_tolerance: Option<f64>,
    /// The file has damaged parts; what could be read is here.
    pub damaged: bool,
    pub layers: Vec<SceneLayer>,
    pub patterns: Vec<ScenePattern>,
    pub groups: BTreeMap<i32, String>,
    pub definitions: Vec<SceneDefinition>,
    pub objects: Vec<SceneObject>,
    /// Objects left out, by reason.
    pub skipped: BTreeMap<String, u64>,
}
impl SceneFile {
    fn meshes(units_known: bool) -> Self {
        Self {
            rhino_version: None, millimeters_per_unit: 1., units_known, tolerance_mm: None, angle_tolerance: None,
            damaged: false, layers: Vec::new(), patterns: Vec::new(), groups: BTreeMap::new(),
            definitions: Vec::new(), objects: Vec::new(), skipped: BTreeMap::new(),
        }
    }
    fn push(&mut self, name: String, color: Option<[u8; 4]>, geometry: Geometry) {
        self.objects.push(SceneObject {
            id: Uuid::new_v4(), name, layer: None, hidden: false, locked: false, color, groups: Vec::new(),
            pattern: None, member: false, isocurves: true, shape: SceneShape::Geometry(geometry),
        });
    }
    pub fn skip(&mut self, reason: &str, count: u64) {
        if count != 0 { *self.skipped.entry(reason.to_owned()).or_default() += count; }
    }
}

// ---------------------------------------------------------------------------
// Native scene file

const MAGIC: &[u8; 8] = b"OM9SCN01";

#[derive(Deserialize)]
struct MeshInfo { vertices: usize, faces: usize, normals: bool, colors: bool }
fn shown() -> bool { true }
#[derive(Deserialize)]
struct ObjectRecord {
    id: Uuid,
    name: String,
    layer: Option<Uuid>,
    hidden: bool,
    locked: bool,
    member: bool,
    #[serde(default = "shown")]
    isocurves: bool,
    color: Option<[u8; 4]>,
    groups: Vec<i32>,
    pattern: Option<Uuid>,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    subd: bool,
    #[serde(default)]
    geometry: Option<Geometry>,
    #[serde(default)]
    mesh: Option<MeshInfo>,
    #[serde(default)]
    payload: usize,
    #[serde(default)]
    points: usize,
    #[serde(default)]
    colors: bool,
    #[serde(default)]
    definition: Option<Uuid>,
    #[serde(default)]
    transform: Option<Transform>,
}
#[derive(Deserialize)]
#[serde(tag = "record", rename_all = "lowercase")]
enum TableRecord {
    Header {
        version: u32,
        millimeters_per_unit: f64,
        units_known: bool,
        read_warnings: u64,
        #[serde(default)]
        tolerance_mm: Option<f64>,
        #[serde(default)]
        angle_tolerance: Option<f64>,
    },
    Layer { id: Uuid, parent: Option<Uuid>, name: String, visible: bool, locked: bool, color: [u8; 4], pattern: Option<Uuid>, order: i32, current: bool },
    Pattern { id: Uuid, name: String, segments: Vec<(f64, u32)> },
    Group { index: i32, name: String },
    Definition { id: Uuid, name: String, members: Vec<Uuid> },
    End { skipped: BTreeMap<String, u64> },
}

struct Blob<'a>(&'a [u8]);
impl<'a> Blob<'a> {
    fn take(&mut self, bytes: usize) -> Result<&'a [u8]> {
        if bytes > self.0.len() { return Err(Error::Invalid("scene data length")); }
        let (head, tail) = self.0.split_at(bytes);
        self.0 = tail;
        Ok(head)
    }
    fn array(&mut self, count: usize, width: usize) -> Result<&'a [u8]> {
        self.take(count.checked_mul(width).ok_or(Error::Overflow("scene data length"))?)
    }
    fn points(&mut self, count: usize) -> Result<Vec<[f64; 3]>> {
        Ok(self.array(count, 24)?.chunks_exact(24)
            .map(|p| std::array::from_fn(|i| f64::from_le_bytes(p[i * 8..i * 8 + 8].try_into().expect("chunk")))).collect())
    }
    fn colors(&mut self, count: usize) -> Result<Vec<[u8; 4]>> {
        Ok(self.array(count, 4)?.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect())
    }
    fn mesh(&mut self, info: &MeshInfo) -> Result<Mesh> {
        let vertices = self.points(info.vertices)?;
        let faces = self.array(info.faces, 16)?.chunks_exact(16).map(|f| {
            let face: [u32; 4] = std::array::from_fn(|i| u32::from_le_bytes(f[i * 4..i * 4 + 4].try_into().expect("chunk")));
            if face[3] == face[2] { face[..3].to_vec() } else { face.to_vec() }
        }).collect();
        let normals = if info.normals {
            self.array(info.vertices, 12)?.chunks_exact(12)
                .map(|n| std::array::from_fn(|i| f64::from(f32::from_le_bytes(n[i * 4..i * 4 + 4].try_into().expect("chunk"))))).collect()
        } else { Vec::new() };
        let colors = if info.colors { self.colors(info.vertices)? } else { Vec::new() };
        Ok(Mesh { vertices, faces, normals, colors, corner_uvs: Vec::new() })
    }
}

/// Decode the private output of `om9-exchange-native --read-scene`. `canceled`
/// is asked between records.
pub fn decode_native_scene(bytes: &[u8], canceled: impl Fn() -> bool) -> Result<SceneFile> {
    #[derive(Deserialize)]
    struct Tag<'a> { record: &'a str }
    let json = |error: serde_json::Error| Error::Io(format!("scene record: {error}"));
    let mut input = Blob(bytes.strip_prefix(MAGIC).ok_or(Error::Invalid("scene file header"))?);
    let mut file = SceneFile::meshes(false);
    let mut layers = Vec::new();
    loop {
        if canceled() { return Err(Error::Canceled); }
        let size = u32::from_le_bytes(input.take(4)?.try_into().expect("four bytes")) as usize;
        let text = input.take(size)?;
        let blob = u64::from_le_bytes(input.take(8)?.try_into().expect("eight bytes"));
        let mut blob = Blob(input.take(usize::try_from(blob).map_err(|_| Error::Overflow("scene data length"))?)?);
        if serde_json::from_slice::<Tag>(text).map_err(json)?.record == "object" {
            // Only geometry outside OM9's own rules fails here.
            let Ok(object) = serde_json::from_slice::<ObjectRecord>(text) else { file.skip("unreadable", 1); continue; };
            let shape = match object.kind.as_str() {
                "geometry" => SceneShape::Geometry(object.geometry.ok_or(Error::Invalid("scene geometry"))?),
                "mesh" => {
                    let mesh = blob.mesh(&object.mesh.ok_or(Error::Invalid("scene mesh"))?)?;
                    if object.subd { SceneShape::SubdMesh(mesh) } else { SceneShape::Geometry(Geometry::Mesh(mesh)) }
                }
                "brep" => {
                    let payload = blob.take(object.payload)?.to_vec();
                    let mesh = object.mesh.map(|info| blob.mesh(&info)).transpose()?;
                    SceneShape::Solid { payload, mesh }
                }
                "cloud" => {
                    let points = blob.points(object.points)?;
                    let colors = if object.colors { blob.colors(object.points)? } else { Vec::new() };
                    SceneShape::Geometry(Geometry::Cloud(Cloud { points, normals: Vec::new(), colors, hidden: Vec::new() }))
                }
                "instance" => SceneShape::Instance {
                    definition: object.definition.ok_or(Error::Invalid("scene block"))?,
                    transform: object.transform.ok_or(Error::Invalid("scene block placement"))?,
                },
                _ => return Err(Error::Invalid("scene object kind")),
            };
            file.objects.push(SceneObject { id: object.id, name: object.name, layer: object.layer, hidden: object.hidden,
                locked: object.locked, color: object.color, groups: object.groups, pattern: object.pattern, member: object.member, isocurves: object.isocurves, shape });
            continue;
        }
        match serde_json::from_slice::<TableRecord>(text).map_err(json)? {
            TableRecord::Header { version, millimeters_per_unit, units_known, read_warnings, tolerance_mm, angle_tolerance } => {
                // Rhino 5 and later write 50, 60, ...
                file.rhino_version = Some(if version >= 50 { version / 10 } else { version });
                file.millimeters_per_unit = millimeters_per_unit;
                file.units_known = units_known;
                file.tolerance_mm = tolerance_mm;
                file.angle_tolerance = angle_tolerance;
                file.damaged = read_warnings != 0;
            }
            TableRecord::Layer { id, parent, name, visible, locked, color, pattern, order, current } =>
                layers.push((order, SceneLayer { id, parent, name, visible, locked, color, pattern, current })),
            TableRecord::Pattern { id, name, segments } => file.patterns.push(ScenePattern { id, name, segments }),
            TableRecord::Group { index, name } => { file.groups.insert(index, name); }
            TableRecord::Definition { id, name, members } => file.definitions.push(SceneDefinition { id, name, members }),
            TableRecord::End { skipped } => {
                for (reason, count) in skipped { file.skip(&reason, count); }
                break;
            }
        }
    }
    layers.sort_by_key(|(order, _)| *order);
    file.layers = layers.into_iter().map(|(_, layer)| layer).collect();
    Ok(file)
}

// ---------------------------------------------------------------------------
// Vertex welding

/// Joins equal positions. STL repeats every corner of every triangle, so this
/// is the hot loop of a large file: open addressing, no per-entry allocation.
struct Welder { slots: Vec<u32>, points: Vec<[f64; 3]>, mask: usize }
impl Welder {
    fn new(expected: usize) -> Self {
        let size = expected.max(8).saturating_mul(2).next_power_of_two();
        Self { slots: vec![u32::MAX; size], points: Vec::with_capacity(expected), mask: size - 1 }
    }
    fn hash(point: &[f64; 3]) -> usize {
        let mut h = 0x9e37_79b9_7f4a_7c15_u64;
        for value in point { h = (h ^ value.to_bits()).wrapping_mul(0xff51_afd7_ed55_8ccd); h ^= h >> 32; }
        h as usize
    }
    fn add(&mut self, point: [f64; 3]) -> u32 {
        // -0 and 0 are one position.
        let point = point.map(|v| v + 0.);
        let mut at = Self::hash(&point) & self.mask;
        loop {
            let slot = self.slots[at];
            if slot == u32::MAX { break; }
            if self.points[slot as usize] == point { return slot; }
            at = (at + 1) & self.mask;
        }
        let index = self.points.len() as u32;
        self.slots[at] = index;
        self.points.push(point);
        if self.points.len() * 2 > self.slots.len() { self.grow(); }
        index
    }
    fn grow(&mut self) {
        let size = self.slots.len() * 2;
        self.mask = size - 1;
        self.slots = vec![u32::MAX; size];
        for (index, point) in self.points.iter().enumerate() {
            let mut at = Self::hash(point) & self.mask;
            while self.slots[at] != u32::MAX { at = (at + 1) & self.mask; }
            self.slots[at] = index as u32;
        }
    }
}
fn plain_mesh(vertices: Vec<[f64; 3]>, faces: Vec<Vec<u32>>) -> Mesh {
    Mesh { vertices, faces, normals: Vec::new(), colors: Vec::new(), corner_uvs: Vec::new() }
}

// ---------------------------------------------------------------------------
// STL

/// Read a binary or text STL. STL has no unit; coordinates are millimetres, the
/// convention of jewellery and 3D printing.
pub fn read_stl(bytes: &[u8], canceled: impl Fn() -> bool) -> Result<SceneFile> {
    let mut file = SceneFile::meshes(false);
    let count = bytes.get(80..84).map(|raw| u32::from_le_bytes(raw.try_into().expect("four bytes")) as usize);
    let body = count.and_then(|count| count.checked_mul(50)).and_then(|size| size.checked_add(84));
    let text = bytes.trim_ascii_start().get(..5).is_some_and(|head| head.eq_ignore_ascii_case(b"solid"));
    // Many binary files also start with "solid", so an exact size decides first.
    let binary = body.is_some_and(|size| size == bytes.len() || (!text && size <= bytes.len()));
    if binary { stl_binary(bytes, count.unwrap_or(0), &canceled, &mut file)?; }
    else if text { stl_text(bytes, &canceled, &mut file)?; }
    else { return Err(Error::Invalid("not an STL file, or the file is cut short")); }
    if file.objects.is_empty() { return Err(Error::Invalid("the STL file has no triangles")); }
    Ok(file)
}
fn stl_binary(bytes: &[u8], count: usize, canceled: &dyn Fn() -> bool, file: &mut SceneFile) -> Result<()> {
    let mut welder = Welder::new(count / 2 + 8);
    let mut faces = Vec::with_capacity(count);
    let mut dropped = 0;
    for (index, record) in bytes[84..84 + count * 50].chunks_exact(50).enumerate() {
        if index % 65536 == 0 && canceled() { return Err(Error::Canceled); }
        let value = |i: usize| f64::from(f32::from_le_bytes(record[12 + i * 4..16 + i * 4].try_into().expect("record")));
        let corners: [[f64; 3]; 3] = std::array::from_fn(|c| std::array::from_fn(|i| value(c * 3 + i)));
        push_triangle(&mut welder, &mut faces, corners, &mut dropped);
    }
    file.skip("faces", dropped);
    if !faces.is_empty() { file.push(String::new(), None, Geometry::Mesh(plain_mesh(welder.points, faces))); }
    Ok(())
}
fn push_triangle(welder: &mut Welder, faces: &mut Vec<Vec<u32>>, corners: [[f64; 3]; 3], dropped: &mut u64) {
    if corners.iter().flatten().any(|v| !v.is_finite()) || corners[0] == corners[1] || corners[1] == corners[2] || corners[0] == corners[2] {
        *dropped += 1;
        return;
    }
    faces.push(corners.map(|corner| welder.add(corner)).to_vec());
}
fn stl_text(bytes: &[u8], canceled: &dyn Fn() -> bool, file: &mut SceneFile) -> Result<()> {
    let mut welder = Welder::new(bytes.len() / 400);
    let (mut faces, mut corners, mut name, mut dropped) = (Vec::new(), Vec::new(), String::new(), 0);
    for (index, line) in bytes.split(|byte| matches!(byte, b'\n' | b'\r')).enumerate() {
        if index % 65536 == 0 && canceled() { return Err(Error::Canceled); }
        let mut words = words(line);
        let Some(word) = words.next() else { continue; };
        if word.eq_ignore_ascii_case(b"vertex") {
            corners.push(point(&mut words).ok_or(Error::Invalid("STL vertex"))?);
        } else if word.eq_ignore_ascii_case(b"endfacet") {
            // Some writers keep polygon facets; a fan is what they mean.
            for at in 1..corners.len().saturating_sub(1) {
                push_triangle(&mut welder, &mut faces, [corners[0], corners[at], corners[at + 1]], &mut dropped);
            }
            corners.clear();
        } else if word.eq_ignore_ascii_case(b"solid") {
            name = String::from_utf8_lossy(line.trim_ascii()[5..].trim_ascii()).into_owned();
        } else if word.eq_ignore_ascii_case(b"endsolid") && !faces.is_empty() {
            let points = std::mem::replace(&mut welder, Welder::new(8)).points;
            file.push(std::mem::take(&mut name), None, Geometry::Mesh(plain_mesh(points, std::mem::take(&mut faces))));
        }
    }
    if !faces.is_empty() { file.push(name, None, Geometry::Mesh(plain_mesh(welder.points, faces))); }
    file.skip("faces", dropped);
    Ok(())
}

// ---------------------------------------------------------------------------
// OBJ

fn words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(|byte| byte.is_ascii_whitespace()).filter(|word| !word.is_empty())
}
fn number(word: &[u8]) -> Option<f64> {
    std::str::from_utf8(word).ok()?.parse::<f64>().ok().filter(|value| value.is_finite())
}
fn point<'a>(words: &mut impl Iterator<Item = &'a [u8]>) -> Option<[f64; 3]> {
    Some([number(words.next()?)?, number(words.next()?)?, number(words.next()?)?])
}

/// Material colours of an OBJ library (`Kd`), by material name.
pub fn read_mtl(bytes: &[u8]) -> HashMap<Vec<u8>, [u8; 4]> {
    let mut colors = HashMap::new();
    let mut current = Vec::new();
    for line in bytes.split(|byte| matches!(byte, b'\n' | b'\r')) {
        let mut parts = words(line);
        match parts.next() {
            Some(b"newmtl") => current = line.trim_ascii()[6..].trim_ascii().to_vec(),
            Some(b"Kd") => if let Some(kd) = point(&mut parts) {
                let [r, g, b] = kd.map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
                colors.insert(current.clone(), [r, g, b, 255]);
            },
            _ => {}
        }
    }
    colors
}

/// The object being collected; file-wide vertex numbers become local ones.
#[derive(Default)]
struct ObjPart { name: String, color: Option<[u8; 4]>, faces: Vec<Vec<u32>>, normals: Vec<Vec<u32>>, all_normals: bool }

struct ObjReader {
    vertices: Vec<[f64; 3]>,
    colors: Vec<[u8; 4]>,
    normals: Vec<[f64; 3]>,
    part: ObjPart,
    local: Vec<u32>,
    dropped: u64,
    file: SceneFile,
}

/// Read a Wavefront OBJ. `library` opens a material library named in the file,
/// or returns `None`. OBJ has no unit; coordinates are taken as millimetres and
/// the axes as written.
pub fn read_obj(bytes: &[u8], mut library: impl FnMut(&str) -> Option<Vec<u8>>, canceled: impl Fn() -> bool) -> Result<SceneFile> {
    let mut reader = ObjReader { vertices: Vec::new(), colors: Vec::new(), normals: Vec::new(),
        part: ObjPart { all_normals: true, ..ObjPart::default() }, local: Vec::new(), dropped: 0, file: SceneFile::meshes(false) };
    let mut materials: HashMap<Vec<u8>, [u8; 4]> = HashMap::new();
    let mut named_objects = false;
    let mut joined: Vec<u8> = Vec::new();
    let mut known = false;
    for (index, raw) in bytes.split(|byte| *byte == b'\n').enumerate() {
        if index % 65536 == 0 && canceled() { return Err(Error::Canceled); }
        let raw = raw.trim_ascii_end();
        // A trailing backslash continues the statement on the next line.
        if let Some(head) = raw.strip_suffix(b"\\") { joined.extend_from_slice(head); joined.push(b' '); continue; }
        let mut whole = std::mem::take(&mut joined);
        let line = if whole.is_empty() { raw } else { whole.extend_from_slice(raw); whole.as_slice() };
        let mut parts = words(line);
        let Some(word) = parts.next() else { continue; };
        match word {
            b"v" => {
                let vertex = point(&mut parts).ok_or(Error::Invalid("OBJ vertex"))?;
                let rest: Vec<f64> = parts.map_while(number).collect();
                // "v x y z r g b": the common vertex-colour extension.
                if rest.len() >= 3 && reader.colors.len() == reader.vertices.len() {
                    let scale = if rest[..3].iter().all(|v| *v <= 1.) { 255. } else { 1. };
                    let c = |i: usize| (rest[i] * scale).clamp(0., 255.).round() as u8;
                    reader.colors.push([c(0), c(1), c(2), 255]);
                }
                reader.vertices.push(vertex);
                known = true;
            }
            b"vn" => reader.normals.push(point(&mut parts).unwrap_or([0.; 3])),
            b"f" => { reader.face(&mut parts); known = true; }
            b"l" => {
                let ids: Vec<u32> = parts.filter_map(|word| reader.index(word.split(|b| *b == b'/').next()?, reader.vertices.len())).collect();
                reader.line(&ids);
            }
            b"p" => for word in parts {
                if let Some(id) = reader.index(word, reader.vertices.len()) {
                    let at = reader.vertices[id as usize];
                    reader.file.push(String::new(), None, Geometry::Point(at));
                }
            },
            b"o" | b"g" => {
                let object = word == b"o";
                // With "o" records, groups only divide an object further.
                if object || !named_objects {
                    reader.finish()?;
                    named_objects |= object;
                    reader.part.name = String::from_utf8_lossy(line.trim_ascii()[1..].trim_ascii()).into_owned();
                }
            }
            b"mtllib" => {
                let name = String::from_utf8_lossy(line.trim_ascii()[6..].trim_ascii()).into_owned();
                if let Some(bytes) = library(&name) { materials.extend(read_mtl(&bytes)); }
            }
            b"usemtl" => {
                let color = materials.get(line.trim_ascii()[6..].trim_ascii()).copied();
                if color != reader.part.color {
                    // Different colours in one object become separate meshes.
                    let name = reader.part.name.clone();
                    reader.finish()?;
                    reader.part.name = name;
                    reader.part.color = color;
                }
            }
            b"curv" | b"curv2" | b"surf" | b"cstype" => { if word != b"cstype" { reader.file.skip("other", 1); } known = true; }
            _ => {}
        }
    }
    reader.finish()?;
    let dropped = reader.dropped;
    reader.file.skip("faces", dropped);
    if !known { return Err(Error::Invalid("not an OBJ file")); }
    if reader.file.objects.is_empty() { return Err(Error::Invalid("the OBJ file has no faces, lines or points")); }
    Ok(reader.file)
}
impl ObjReader {
    /// OBJ counts from 1; negative numbers count back from the latest record.
    fn index(&self, word: &[u8], count: usize) -> Option<u32> {
        let value: i64 = std::str::from_utf8(word).ok()?.parse().ok()?;
        let index = if value > 0 { value - 1 } else if value < 0 { count as i64 + value } else { return None; };
        (index >= 0 && (index as usize) < count).then_some(index as u32)
    }
    fn face<'a>(&mut self, parts: &mut impl Iterator<Item = &'a [u8]>) {
        let (mut corners, mut normals): (Vec<u32>, Vec<u32>) = (Vec::with_capacity(4), Vec::with_capacity(4));
        for word in parts {
            let mut fields = word.split(|byte| *byte == b'/');
            let Some(vertex) = fields.next().and_then(|field| self.index(field, self.vertices.len())) else { self.dropped += 1; return; };
            if corners.contains(&vertex) { continue; }
            corners.push(vertex);
            if let Some(normal) = fields.nth(1).and_then(|field| self.index(field, self.normals.len())) { normals.push(normal); }
        }
        if corners.len() < 3 { self.dropped += 1; return; }
        if normals.len() != corners.len() { self.part.all_normals = false; normals.clear(); }
        if corners.len() <= 4 {
            self.part.normals.push(normals);
            self.part.faces.push(corners);
            return;
        }
        let points: Vec<_> = corners.iter().map(|id| self.vertices[*id as usize]).collect();
        for triangle in triangulate(&points) {
            self.part.normals.push(if normals.is_empty() { Vec::new() } else { triangle.iter().map(|i| normals[*i]).collect() });
            self.part.faces.push(triangle.iter().map(|i| corners[*i]).collect());
        }
    }
    fn line(&mut self, ids: &[u32]) {
        let mut segments = Vec::new();
        for pair in ids.windows(2) {
            let [start, end] = [self.vertices[pair[0] as usize], self.vertices[pair[1] as usize]];
            if start != end { segments.push(Curve::Line { start, end, domain: [0., 1.] }); }
        }
        let curve = match segments.len() {
            0 => return,
            1 => segments.remove(0),
            _ => Curve::Polycurve { segments, reversed: false },
        };
        let name = self.part.name.clone();
        self.file.push(name, self.part.color, Geometry::Curve(curve));
    }
    /// Close the current object and start the next one.
    fn finish(&mut self) -> Result<()> {
        let part = std::mem::replace(&mut self.part, ObjPart { all_normals: true, ..ObjPart::default() });
        if part.faces.is_empty() { return Ok(()); }
        self.local.resize(self.vertices.len(), u32::MAX);
        let mut used: Vec<u32> = Vec::new();
        let mut faces = part.faces;
        // A vertex keeps its normal only while every face agrees on it; hard
        // edges need the normals OM9 computes from the faces.
        let mut shared = part.all_normals && !self.normals.is_empty();
        let mut vertex_normals: Vec<u32> = Vec::new();
        for (face, normals) in faces.iter_mut().zip(&part.normals) {
            for (corner, vertex) in face.iter_mut().enumerate() {
                let slot = &mut self.local[*vertex as usize];
                if *slot == u32::MAX {
                    *slot = used.len() as u32;
                    used.push(*vertex);
                    if shared { vertex_normals.push(normals[corner]); }
                } else if shared && vertex_normals[*slot as usize] != normals[corner]
                    && self.normals[vertex_normals[*slot as usize] as usize] != self.normals[normals[corner] as usize] { shared = false; }
                *vertex = *slot;
            }
        }
        let vertices = used.iter().map(|id| self.vertices[*id as usize]).collect();
        let colors = if !self.colors.is_empty() && self.colors.len() == self.vertices.len() {
            used.iter().map(|id| self.colors[*id as usize]).collect()
        } else { Vec::new() };
        let mut normals = Vec::new();
        if shared {
            for id in &vertex_normals {
                let n = self.normals[*id as usize];
                let length = n.iter().map(|v| v * v).sum::<f64>().sqrt();
                if length.is_nan() || length <= 1e-12 { normals.clear(); break; }
                normals.push(n.map(|v| v / length));
            }
        }
        for id in used { self.local[id as usize] = u32::MAX; }
        self.file.push(part.name, part.color, Geometry::Mesh(Mesh { vertices, faces, normals, colors, corner_uvs: Vec::new() }));
        Ok(())
    }
}

/// Ear clipping in the plane of the polygon, so that concave faces stay inside
/// their outline. A polygon without a usable plane falls back to a fan.
fn triangulate(points: &[[f64; 3]]) -> Vec<[usize; 3]> {
    let count = points.len();
    let mut normal = [0.; 3];
    for i in 0..count {
        let (a, b) = (points[i], points[(i + 1) % count]);
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            normal[axis] += (a[u] - b[u]) * (a[v] + b[v]);
        }
    }
    let axis = (0..3).max_by(|a, b| f64::abs(normal[*a]).total_cmp(&f64::abs(normal[*b]))).unwrap_or(2);
    let (u, v) = if normal[axis] >= 0. { ((axis + 1) % 3, (axis + 2) % 3) } else { ((axis + 2) % 3, (axis + 1) % 3) };
    let flat: Vec<[f64; 2]> = points.iter().map(|p| [p[u], p[v]]).collect();
    let cross = |a: usize, b: usize, c: usize| (flat[b][0] - flat[a][0]) * (flat[c][1] - flat[a][1]) - (flat[b][1] - flat[a][1]) * (flat[c][0] - flat[a][0]);
    let mut ring: Vec<usize> = (0..count).collect();
    let mut output = Vec::with_capacity(count - 2);
    while ring.len() > 3 {
        let size = ring.len();
        let ear = (0..size).find(|i| {
            let (a, b, c) = (ring[(i + size - 1) % size], ring[*i], ring[(i + 1) % size]);
            cross(a, b, c) > 0. && !ring.iter().any(|p| *p != a && *p != b && *p != c
                && cross(a, b, *p) >= 0. && cross(b, c, *p) >= 0. && cross(c, a, *p) >= 0.)
        });
        // Collinear or crossed remainder: any corner closes it.
        let i = ear.unwrap_or(1);
        output.push([ring[(i + size - 1) % size], ring[i], ring[(i + 1) % size]]);
        ring.remove(i);
    }
    output.push([ring[0], ring[1], ring[2]]);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh(object: &SceneObject) -> &Mesh {
        let SceneShape::Geometry(Geometry::Mesh(mesh)) = &object.shape else { panic!("mesh expected") };
        mesh
    }
    fn binary_stl(triangles: &[[[f32; 3]; 3]], head: &[u8]) -> Vec<u8> {
        let mut out = head.to_vec();
        out.resize(80, 0);
        out.extend_from_slice(&(triangles.len() as u32).to_le_bytes());
        for t in triangles {
            out.extend_from_slice(&[0; 12]);
            for v in t.iter().flatten() { out.extend_from_slice(&v.to_le_bytes()); }
            out.extend_from_slice(&[0; 2]);
        }
        out
    }
    fn signed_volume(mesh: &Mesh) -> f64 {
        mesh.faces.iter().map(|f| {
            let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[f[i] as usize]);
            (a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.
        }).sum()
    }
    const TETRA: [[[f32; 3]; 3]; 4] = [
        [[0., 0., 0.], [0., 1., 0.], [1., 0., 0.]], [[0., 0., 0.], [1., 0., 0.], [0., 0., 1.]],
        [[0., 0., 0.], [0., 0., 1.], [0., 1., 0.]], [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
    ];

    #[test]
    fn binary_stl_is_welded_even_when_the_header_says_solid() {
        for head in [&b"solid made by a binary writer"[..], b"any"] {
            let file = read_stl(&binary_stl(&TETRA, head), || false).unwrap();
            let mesh = mesh(&file.objects[0]);
            assert_eq!((mesh.vertices.len(), mesh.faces.len()), (4, 4));
            assert!((signed_volume(mesh) - 1. / 6.).abs() < 1e-12);
        }
    }
    #[test]
    fn negative_zero_and_degenerate_triangles_do_not_split_the_mesh() {
        let mut triangles = TETRA.to_vec();
        triangles[0][0] = [-0., 0., -0.];
        triangles.push([[1., 1., 1.], [1., 1., 1.], [2., 0., 0.]]);
        let file = read_stl(&binary_stl(&triangles, b""), || false).unwrap();
        assert_eq!(mesh(&file.objects[0]).vertices.len(), 4);
        assert_eq!(file.skipped["faces"], 1);
    }
    #[test]
    fn text_stl_keeps_each_named_solid_with_any_line_ending() {
        let one = "solid Ring A\nfacet normal 0 0 1\n outer loop\n  vertex 0 0 0\n  vertex 1.5e0 0 0\n  vertex 0 1 0\n endloop\nendfacet\nendsolid Ring A\n";
        let text = format!("{one}{}", one.replace("Ring A", "B"));
        for text in [text.clone(), text.replace('\n', "\r\n"), text.replace('\n', "\r")] {
            let file = read_stl(text.as_bytes(), || false).unwrap();
            assert_eq!(file.objects.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(), ["Ring A", "B"]);
            assert_eq!(mesh(&file.objects[1]).vertices[1], [1.5, 0., 0.]);
        }
    }
    #[test]
    fn broken_stl_is_refused_with_a_reason() {
        let whole = binary_stl(&TETRA, b"");
        assert!(read_stl(&whole[..whole.len() - 1], || false).is_err());
        assert!(read_stl(b"", || false).is_err());
        assert!(read_stl(b"solid empty\nendsolid", || false).is_err());
        assert_eq!(read_stl(&whole, || true), Err(Error::Canceled));
    }
    #[test]
    fn obj_reads_objects_quads_relative_numbers_and_materials() {
        let text = b"mtllib a b.mtl\no Shank\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nusemtl gold\nf 1/1/1 2/2/1 3 \\\n 4\no Head\nusemtl none\nv 0 0 1\nf -5 -4 -1\nl 1 2 3\np 4\n";
        let mut asked = Vec::new();
        let file = read_obj(text, |name| { asked.push(name.to_owned()); Some(b"newmtl gold\nKd 1 0.5 0\n".to_vec()) }, || false).unwrap();
        assert_eq!(asked, ["a b.mtl"]);
        let names: Vec<_> = file.objects.iter().map(|o| (o.name.as_str(), o.color)).collect();
        assert_eq!(names, [("Shank", Some([255, 128, 0, 255])), ("Head", None), ("", None), ("Head", None)]);
        assert_eq!(mesh(&file.objects[0]).faces, [vec![0, 1, 2, 3]]);
        let head = mesh(&file.objects[3]);
        assert_eq!((head.vertices.clone(), head.faces.clone()), (vec![[0., 0., 0.], [1., 0., 0.], [0., 0., 1.]], vec![vec![0, 1, 2]]));
    }
    #[test]
    fn obj_normals_stay_only_where_faces_agree() {
        let smooth = b"v 0 0 0\nv 1 0 0\nv 0 1 0\nv 1 1 0\nvn 0 0 2\nf 1//1 2//1 3//1\nf 2//1 4//1 3//1\n";
        let file = read_obj(smooth, |_| None, || false).unwrap();
        assert_eq!(mesh(&file.objects[0]).normals, [[0., 0., 1.]; 4]);
        let hard = b"v 0 0 0\nv 1 0 0\nv 0 1 0\nv 1 1 0\nvn 0 0 1\nvn 0 1 0\nf 1//1 2//1 3//1\nf 2//2 4//2 3//2\n";
        assert!(mesh(&read_obj(hard, |_| None, || false).unwrap().objects[0]).normals.is_empty());
    }
    #[test]
    fn concave_obj_polygon_keeps_its_area() {
        // An L shape, listed in both directions.
        for (order, sign) in [("1 2 3 4 5 6", 1.), ("6 5 4 3 2 1", -1.)] {
            let text = format!("v 0 0 3\nv 2 0 3\nv 2 1 3\nv 1 1 3\nv 1 2 3\nv 0 2 3\nf {order}\n");
            let file = read_obj(text.as_bytes(), |_| None, || false).unwrap();
            let mesh = mesh(&file.objects[0]);
            let areas: Vec<f64> = mesh.faces.iter().map(|f| {
                let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[f[i] as usize]);
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2. * sign
            }).collect();
            assert!(areas.iter().all(|a| *a > 0.), "{areas:?}");
            assert!((areas.iter().sum::<f64>() - 3.).abs() < 1e-12);
        }
    }
    #[test]
    fn unrelated_text_is_not_an_obj() {
        assert!(read_obj(b"hello\nworld\n", |_| None, || false).is_err());
        assert!(read_obj(b"v 1 2\n", |_| None, || false).is_err());
    }
    #[test]
    fn cut_native_scene_is_refused() {
        let mut bytes = MAGIC.to_vec();
        let json = br#"{"record":"end","skipped":{"annotation":2}}"#;
        bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
        bytes.extend_from_slice(json);
        bytes.extend_from_slice(&0u64.to_le_bytes());
        assert_eq!(decode_native_scene(&bytes, || false).unwrap().skipped["annotation"], 2);
        for end in 0..bytes.len() { assert!(decode_native_scene(&bytes[..end], || false).is_err(), "{end}"); }
    }
}
