// SPDX-License-Identifier: LGPL-2.1-or-later
//! Tools > Metal Weights: weld the selected bodies into one before weighing.
//!
//! Bodies that overlap (a prong pushed into a band, a head sunk into a shank) must not count the
//! shared metal twice. The weld never edits the document; it runs on the captured sources:
//!
//! 1. Every leaf solid is measured exactly (OCCT volume integral) and meshed finely.
//! 2. A parallel ray cast merges the meshes without any Boolean and finds the overlap. When no
//!    body overlaps another, the exact volumes are simply added.
//! 3. Overlapping B-Reps are fused in one OCCT General Fuse with a fuzzy ladder
//!    (0.0001 → 0.001 → 0.01 mm). Fuzzy merges coinciding faces and edges, which used to make
//!    a Boolean fail until bodies were nudged apart; nothing is ever nudged here.
//! 4. The fused volume is checked against the ray cast (corrected per part by its exact volume)
//!    and against the rules union ≤ sum and union ≥ largest body. A fuse that fails or breaks a
//!    rule is replaced by the ray-cast volume, and the report says so.
use om9_core::{
    Error, Result,
    geometry::{Geometry, Transform},
    identity::ObjectId,
    metal_union::{BodyIndex, PartMesh, RayUnion, bounds, ray_union, ray_union_window, spacing_for},
    model::{Document, Entity},
    transaction::Cancellation,
};
use om9_kernel::metal::{FUZZY_LADDER_MM, WorldMesh, fuse_volume, mesh_placed};
use std::sync::Arc;

/// Chordal deflection for the check meshes (mm).
const CHECK_DEFLECTION_MM: f64 = 0.004;
/// Ray budget for one weld (about 2 million rays) and the coarsest grid spacing allowed.
const TARGET_RAYS: usize = 2_000_000;
const MAX_SPACING_MM: f64 = 0.05;
/// Relative agreement between the fused volume and the ray cast that counts as verified.
pub const VERIFIED_RELATIVE: f64 = 0.001;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WeldMethod {
    /// One body: nothing to weld.
    Single,
    /// Several bodies that do not overlap: exact volumes added.
    Disjoint,
    /// OCCT fused the overlapping bodies with this fuzzy value (mm).
    Occt { fuzzy_mm: f64 },
    /// The fuse failed or meshes were selected: ray-cast union, corrected per part.
    RayCast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeldStatus {
    /// The two independent measurements agree within 0.1 %.
    Verified,
    /// A number is given but the measurements differ, or only one method could run.
    Uncertain,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WeldPart {
    pub object: ObjectId,
    pub label: String,
    /// The body's own exact volume, overlaps included (mm³).
    pub own_mm3: f64,
    /// Its share of the welded volume (mm³); shares add up to the welded volume.
    pub share_mm3: f64,
}

#[derive(Debug, Clone)]
pub struct WeldReport {
    pub method: WeldMethod,
    pub status: WeldStatus,
    /// Volume of the welded body (mm³).
    pub union_mm3: f64,
    /// Sum of the bodies' own volumes (mm³).
    pub sum_mm3: f64,
    /// Independent ray-cast volume, when it ran (mm³).
    pub check_mm3: Option<f64>,
    pub parts: Vec<WeldPart>,
    /// World meshes of every leaf, with the object they belong to (for hover and thickness).
    pub meshes: Arc<Vec<(ObjectId, WorldMesh)>>,
    /// Picking index over `meshes` (part = index into `parts`/`meshes`), built in the worker so the
    /// pointer can query part and wall thickness each frame.
    pub index: Arc<BodyIndex>,
    /// Metal removed by the selected stone-seat cutters (mm³), already taken out of
    /// `union_mm3` and the part shares.
    pub removed_mm3: f64,
    pub cutters: usize,
    /// Why the OCCT fuse was not used, when it failed.
    pub fuse_error: Option<String>,
    pub elapsed_ms: u64,
}

impl PartialEq for WeldReport {
    fn eq(&self, other: &Self) -> bool {
        self.method == other.method && self.status == other.status && self.union_mm3 == other.union_mm3
            && self.sum_mm3 == other.sum_mm3 && self.parts == other.parts
    }
}

impl WeldReport {
    /// Write the check meshes (every welded part, world space) as one binary STL, so the welded
    /// body can be opened and inspected in any viewer.
    pub fn write_check_stl(&self, path: &std::path::Path) -> Result<u64> {
        use std::io::Write;
        let triangles: usize = self.meshes.iter().map(|(_, m)| m.triangles.len()).sum();
        let count = u32::try_from(triangles).map_err(|_| Error::Budget("check mesh triangles"))?;
        let mut out = Vec::with_capacity(84 + triangles * 50);
        let mut header = [0u8; 80];
        header[..20].copy_from_slice(b"OM9 metal weld check");
        out.extend_from_slice(&header);
        out.extend_from_slice(&count.to_le_bytes());
        for (_, mesh) in self.meshes.iter() {
            for t in &mesh.triangles {
                let [a, b, c] = t.map(|i| mesh.points[i as usize]);
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-30);
                for value in [n[0] / l, n[1] / l, n[2] / l].into_iter().chain(a).chain(b).chain(c) {
                    out.extend_from_slice(&(value as f32).to_le_bytes());
                }
                out.extend_from_slice(&[0, 0]);
            }
        }
        let mut file = std::fs::File::create(path).map_err(|e| Error::Io(format!("check mesh: {e}")))?;
        file.write_all(&out).map_err(|e| Error::Io(format!("check mesh: {e}")))?;
        Ok(triangles as u64)
    }

    /// Metal counted more than once when the bodies are simply added (mm³).
    pub fn overlap_mm3(&self) -> f64 { (self.sum_mm3 - self.union_mm3).max(0.0) }

    /// Relative difference between the welded and the ray-cast volume.
    pub fn check_relative(&self) -> Option<f64> {
        self.check_mm3.map(|c| ((c - self.union_mm3) / self.union_mm3).abs())
    }

    /// Share of one object (sum over its leaves) in mm³.
    pub fn share_of(&self, object: ObjectId) -> f64 {
        self.parts.iter().filter(|p| p.object == object).map(|p| p.share_mm3).sum()
    }
}

enum Body {
    Source(String),
    Mesh(Vec<[f64; 3]>, Vec<[u32; 3]>),
}

struct Leaf {
    object: ObjectId,
    label: String,
    body: Body,
    placement: Transform,
    exact_mm3: f64,
}

fn collect_leaves(
    document: &Document, ids: &[ObjectId], limits: &om9_core::budget::Limits, cancel: &Cancellation,
) -> Result<Vec<Leaf>> {
    fn visit(document: &Document, root: ObjectId, entity: &Entity, parent: Transform, depth: usize,
        limits: &om9_core::budget::Limits, cancel: &Cancellation, out: &mut Vec<Leaf>) -> Result<()> {
        if cancel.is_canceled() { return Err(Error::Canceled); }
        if out.len() as u64 > limits.max_nodes { return Err(Error::Budget("metal weld bodies")); }
        let placement = parent.compose(entity.placement)?;
        let tolerance_mm = document.effective_tolerance().map(|t| t.absolute_mm).unwrap_or(0.001);
        let body = match &entity.geometry {
            Geometry::Instance(id) => {
                if depth >= limits.max_depth { return Err(Error::Budget("metal weight instance depth")); }
                let definition = document.definitions.get(id).ok_or(Error::Missing("metal weight instance definition"))?;
                for member in &definition.members {
                    visit(document, root, member, placement, depth + 1, limits, cancel, out)?;
                }
                return Ok(());
            }
            Geometry::Brep(brep) => Body::Source(brep.source().to_owned()),
            Geometry::NativeBrep(native) => Body::Source(
                om9_kernel::brep::from_3dm_source_typed_admitted(&native.payload, tolerance_mm, limits, |_, _| Ok(()))?,
            ),
            Geometry::Mesh(mesh) => {
                let points = mesh.vertices.iter().map(|p| placement.point(*p)).collect::<Result<Vec<_>>>()?;
                let mut triangles = Vec::new();
                for face in &mesh.faces {
                    for k in 1..face.len().saturating_sub(1) {
                        triangles.push([face[0], face[k], face[k + 1]]);
                    }
                }
                Body::Mesh(points, triangles)
            }
            _ => return Err(Error::Invalid("metal weights need closed BRep solids")),
        };
        let exact_mm3 = super::metal::measure_metal_leaf_admitted(entity, placement, tolerance_mm, limits, cancel, &mut |_, _| Ok(()))?;
        let label = super::metal::entity_label(entity, &entity.id);
        let placement = if matches!(body, Body::Mesh(..)) { Transform::identity() } else { placement };
        out.push(Leaf { object: root, label, body, placement, exact_mm3 });
        Ok(())
    }
    let mut out = Vec::new();
    for id in ids {
        let entity = document.entities.get(id).ok_or(Error::Missing("metal weight object"))?;
        visit(document, *id, entity, Transform::identity(), 0, limits, cancel, &mut out)?;
    }
    if out.is_empty() { return Err(Error::Missing("metal weight selection")); }
    Ok(out)
}

/// Mesh every leaf, in parallel. A mesh leaf keeps its own triangles (already world-placed).
fn mesh_leaves(leaves: &[Leaf], cancel: &Cancellation) -> Result<Vec<WorldMesh>> {
    let results: Vec<Result<WorldMesh>> = std::thread::scope(|scope| {
        let handles: Vec<_> = leaves.iter().map(|leaf| scope.spawn(move || -> Result<WorldMesh> {
            if cancel.is_canceled() { return Err(Error::Canceled); }
            match &leaf.body {
                Body::Source(source) => mesh_placed(source, leaf.placement, CHECK_DEFLECTION_MM)
                    .map_err(|e| Error::Io(format!("metal weld mesh: {e}"))),
                Body::Mesh(points, triangles) => Ok(WorldMesh { points: points.clone(), triangles: triangles.clone() }),
            }
        })).collect();
        handles.into_iter().map(|h| h.join().unwrap_or(Err(Error::Io("metal weld mesh worker".into())))).collect()
    });
    results.into_iter().collect()
}

/// Ray-cast union with each part's share rescaled by exact/own, which removes the chordal
/// shrink of the check mesh. Returns (corrected union, corrected shares, raw result).
fn corrected_ray(leaves: &[Leaf], meshes: &[WorldMesh], spacing: f64) -> Result<(f64, Vec<f64>, RayUnion)> {
    let parts: Vec<PartMesh<'_>> = meshes.iter().map(|m| PartMesh { points: &m.points, triangles: &m.triangles }).collect();
    let raw = ray_union(&parts, spacing)?;
    let shares: Vec<f64> = leaves.iter().zip(raw.share_mm3.iter().zip(&raw.part_mm3))
        .map(|(leaf, (share, own))| if *own > 0.0 { share * leaf.exact_mm3 / own } else { 0.0 })
        .collect();
    Ok((shares.iter().sum(), shares, raw))
}

/// Weld the metal, then take out the metal inside the selected stone-seat cutters (cutters are
/// never weighed). The removed amount is measured by the ray cast at the fine spacing and taken
/// from each part where it was cut. Read-only.
pub fn weld_minus(document: &Document, ids: &[ObjectId], cutters: &[ObjectId], limits: &om9_core::budget::Limits,
    cancel: &Cancellation) -> Result<WeldReport> {
    let mut report = weld(document, ids, limits, cancel)?;
    if cutters.is_empty() { return Ok(report); }
    let started = std::time::Instant::now();
    let cutter_leaves = collect_leaves(document, cutters, limits, cancel)?;
    let cutter_meshes = mesh_leaves(&cutter_leaves, cancel)?;
    if cancel.is_canceled() { return Err(Error::Canceled); }
    let mut parts: Vec<PartMesh<'_>> = report.meshes.iter().map(|(_, m)| PartMesh { points: &m.points, triangles: &m.triangles }).collect();
    let metal = parts.len();
    let spacing = spacing_for(&parts, TARGET_RAYS, MAX_SPACING_MM) / std::f64::consts::SQRT_2;
    let cutter_parts: Vec<PartMesh<'_>> = cutter_meshes.iter().map(|m| PartMesh { points: &m.points, triangles: &m.triangles }).collect();
    // Rays only over the cutters: elsewhere nothing changes.
    let window = bounds(&cutter_parts).map(|(lo, hi)| ([lo[0] - spacing, lo[1] - spacing], [hi[0] + spacing, hi[1] + spacing]));
    let plain = ray_union_window(&parts, metal, spacing, window)?;
    parts.extend(cutter_parts.iter().copied());
    let cut = ray_union_window(&parts, metal, spacing, window)?;
    let mut removed_total = 0.0;
    for (i, part) in report.parts.iter_mut().enumerate() {
        let mesh = &report.meshes[i].1;
        let own = mesh.triangles.iter().map(|t| {
            let [a, b, c] = t.map(|v| mesh.points[v as usize]);
            (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0
        }).sum::<f64>();
        // Same chordal correction as the shares: exact / mesh volume of this part.
        let correction = if own > 0.0 { part.own_mm3 / own } else { 1.0 };
        let removed = ((plain.share_mm3[i] - cut.share_mm3[i]) * correction).clamp(0.0, part.share_mm3);
        part.share_mm3 -= removed;
        removed_total += removed;
    }
    report.union_mm3 = (report.union_mm3 - removed_total).max(0.0);
    report.removed_mm3 = removed_total;
    report.cutters = cutter_leaves.len();
    report.elapsed_ms += started.elapsed().as_millis() as u64;
    Ok(report)
}

/// Weld and measure the selection. Read-only.
pub fn weld(document: &Document, ids: &[ObjectId], limits: &om9_core::budget::Limits, cancel: &Cancellation) -> Result<WeldReport> {
    let started = std::time::Instant::now();
    let leaves = collect_leaves(document, ids, limits, cancel)?;
    let sum_mm3: f64 = leaves.iter().map(|l| l.exact_mm3).sum();
    let largest = leaves.iter().map(|l| l.exact_mm3).fold(0.0, f64::max);
    let finish = |method, status, union_mm3: f64, shares: Vec<f64>, check_mm3, meshes: Vec<WorldMesh>, fuse_error| {
        // Shares are rescaled so they add up exactly to the reported volume.
        let total: f64 = shares.iter().sum();
        let scale = if total > 0.0 { union_mm3 / total } else { 0.0 };
        let parts = leaves.iter().zip(shares).map(|(leaf, share)| WeldPart {
            object: leaf.object, label: leaf.label.clone(), own_mm3: leaf.exact_mm3, share_mm3: share * scale,
        }).collect();
        let index = BodyIndex::build(&meshes.iter().map(|m| PartMesh { points: &m.points, triangles: &m.triangles }).collect::<Vec<_>>());
        let meshes = leaves.iter().map(|l| l.object).zip(meshes).collect();
        WeldReport { method, status, union_mm3, sum_mm3, check_mm3, parts, meshes: Arc::new(meshes), index: Arc::new(index), removed_mm3: 0.0, cutters: 0, fuse_error,
            elapsed_ms: started.elapsed().as_millis() as u64 }
    };
    let meshes = mesh_leaves(&leaves, cancel)?;
    if cancel.is_canceled() { return Err(Error::Canceled); }
    if leaves.len() == 1 {
        return Ok(finish(WeldMethod::Single, WeldStatus::Verified, sum_mm3, vec![sum_mm3], None, meshes, None));
    }
    let parts: Vec<PartMesh<'_>> = meshes.iter().map(|m| PartMesh { points: &m.points, triangles: &m.triangles }).collect();
    let spacing = spacing_for(&parts, TARGET_RAYS, MAX_SPACING_MM);
    let (ray_mm3, ray_shares, raw) = corrected_ray(&leaves, &meshes, spacing)?;
    if cancel.is_canceled() { return Err(Error::Canceled); }
    // No metal shared between bodies: the exact sum is the answer.
    if raw.overlap_mm3() <= 1e-9 * raw.part_mm3.iter().sum::<f64>().max(1.0) {
        let shares = leaves.iter().map(|l| l.exact_mm3).collect();
        return Ok(finish(WeldMethod::Disjoint, WeldStatus::Verified, sum_mm3, shares, Some(ray_mm3), meshes, None));
    }
    let all_breps = leaves.iter().all(|l| matches!(l.body, Body::Source(_)));
    let mut fuse_error = None;
    if all_breps {
        let inputs: Vec<(&str, Transform)> = leaves.iter().filter_map(|l| match &l.body {
            Body::Source(s) => Some((s.as_str(), l.placement)),
            Body::Mesh(..) => None,
        }).collect();
        match fuse_volume(&inputs, &FUZZY_LADDER_MM) {
            Ok(fused) => {
                let eps = 1e-6 * sum_mm3.max(1.0);
                if fused.union_mm3 <= sum_mm3 + eps && fused.union_mm3 + eps >= largest {
                    let relative = ((ray_mm3 - fused.union_mm3) / fused.union_mm3).abs();
                    let status = if relative <= VERIFIED_RELATIVE { WeldStatus::Verified } else { WeldStatus::Uncertain };
                    return Ok(finish(WeldMethod::Occt { fuzzy_mm: fused.fuzzy_mm }, status, fused.union_mm3, ray_shares,
                        Some(ray_mm3), meshes, None));
                }
                fuse_error = Some(format!("fused volume {:.3} mm³ breaks union ≤ sum / ≥ largest", fused.union_mm3));
            }
            Err(error) => fuse_error = Some(error),
        }
    }
    if cancel.is_canceled() { return Err(Error::Canceled); }
    // Ray cast at a second spacing estimates its own grid error.
    let (fine_mm3, fine_shares, _) = corrected_ray(&leaves, &meshes, spacing / std::f64::consts::SQRT_2)?;
    let relative = ((fine_mm3 - ray_mm3) / fine_mm3).abs();
    let status = if relative <= VERIFIED_RELATIVE { WeldStatus::Verified } else { WeldStatus::Uncertain };
    Ok(finish(WeldMethod::RayCast, status, fine_mm3, fine_shares, Some(ray_mm3), meshes, fuse_error))
}
