// SPDX-License-Identifier: LGPL-2.1-or-later
//! Tools > Metal Weights kernel helpers: one General Fuse of the placed solids with a fuzzy
//! tolerance ladder, and a fine world-space mesh of one solid for the independent check.
//! Both are read-only over canonical BRep sources.
use om9_core::geometry::Transform;
use std::ffi::{c_char, c_int, c_void};

unsafe extern "C" {
    fn om9_occt_metal_fuse(n: usize, sources: *const *const c_char, lengths: *const usize, matrices: *const f64,
        fuzzies: *const f64, fuzzy_count: usize, union_volume: *mut f64, sum_volume: *mut f64, used_fuzzy: *mut f64,
        solids: *mut c_int, message: *mut c_char, capacity: c_int) -> c_int;
    fn om9_occt_metal_mesh(source: *const c_char, length: usize, matrix: *const f64, deflection: f64,
        sink: extern "C" fn(*mut c_void, *const f64, usize, *const u32, usize), context: *mut c_void,
        message: *mut c_char, capacity: c_int) -> c_int;
}

/// The fuzzy tolerances (mm) tried in order. Fuzzy lets OCCT merge faces and edges that touch or
/// coincide without the user nudging bodies apart; it starts far below any jewellery feature.
pub const FUZZY_LADDER_MM: [f64; 3] = [1.0e-4, 1.0e-3, 1.0e-2];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FuseOutcome {
    /// Volume of the fused body (mm³).
    pub union_mm3: f64,
    /// Sum of the input volumes before fusing (mm³).
    pub sum_mm3: f64,
    /// Fuzzy value that produced the body (0 for a single input).
    pub fuzzy_mm: f64,
    pub solids: usize,
}

fn message(buffer: &[u8]) -> String {
    let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

/// Fuse placed canonical sources and measure the result. `Err` carries OCCT's reason when every
/// fuzzy value failed; the caller then falls back to the ray-cast volume.
pub fn fuse_volume(inputs: &[(&str, Transform)], fuzzies: &[f64]) -> Result<FuseOutcome, String> {
    if inputs.is_empty() { return Err("no metal bodies".into()); }
    let pointers: Vec<*const c_char> = inputs.iter().map(|(s, _)| s.as_ptr().cast()).collect();
    let lengths: Vec<usize> = inputs.iter().map(|(s, _)| s.len()).collect();
    let matrices: Vec<f64> = inputs.iter().flat_map(|(_, t)| t.0.into_iter().flatten()).collect();
    let (mut union_mm3, mut sum_mm3, mut fuzzy_mm, mut solids) = (0.0, 0.0, 0.0, 0 as c_int);
    let mut buffer = [0u8; 512];
    // SAFETY: every pointer and length refers to a borrowed buffer that outlives the call.
    let status = unsafe {
        om9_occt_metal_fuse(inputs.len(), pointers.as_ptr(), lengths.as_ptr(), matrices.as_ptr(), fuzzies.as_ptr(),
            fuzzies.len(), &mut union_mm3, &mut sum_mm3, &mut fuzzy_mm, &mut solids, buffer.as_mut_ptr().cast(),
            buffer.len() as c_int)
    };
    if status != 0 { return Err(message(&buffer)); }
    Ok(FuseOutcome { union_mm3, sum_mm3, fuzzy_mm, solids: solids.max(0) as usize })
}

/// World-space triangle mesh of one placed solid, outward oriented.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldMesh {
    pub points: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

extern "C" fn collect(context: *mut c_void, points: *const f64, point_count: usize, triangles: *const u32, triangle_count: usize) {
    // SAFETY: context is the &mut WorldMesh passed below; the arrays live for this callback.
    unsafe {
        let mesh = &mut *(context as *mut WorldMesh);
        let p = std::slice::from_raw_parts(points, point_count * 3);
        let t = std::slice::from_raw_parts(triangles, triangle_count * 3);
        mesh.points = p.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        mesh.triangles = t.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    }
}

/// Mesh one placed source with chordal `deflection_mm`.
pub fn mesh_placed(source: &str, placement: Transform, deflection_mm: f64) -> Result<WorldMesh, String> {
    let mut mesh = WorldMesh::default();
    let matrix: Vec<f64> = placement.0.into_iter().flatten().collect();
    let mut buffer = [0u8; 512];
    // SAFETY: borrowed source and matrix outlive the call; the sink writes only into `mesh`.
    let status = unsafe {
        om9_occt_metal_mesh(source.as_ptr().cast(), source.len(), matrix.as_ptr(), deflection_mm, collect,
            (&mut mesh as *mut WorldMesh).cast(), buffer.as_mut_ptr().cast(), buffer.len() as c_int)
    };
    if status != 0 { return Err(message(&buffer)); }
    Ok(mesh)
}
