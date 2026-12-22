// SPDX-License-Identifier: LGPL-2.1-or-later
//! Shading normals of a solid's display mesh, evaluated on its exact surfaces.
use om9_core::{Error, Result, brep::BrepDisplay, budget::Usage};
use std::ffi::{c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

unsafe extern "C" {
    fn om9_occt_display_normals(source: *const u8, length: usize, points: *const f64, point_count: usize,
        triangles: *const u32, triangle_count: usize, normals: *mut f32,
        checkpoint: unsafe extern "C" fn(*mut c_void) -> c_int, context: *mut c_void,
        message: *mut c_char, capacity: c_int) -> c_int;
}

/// One unit normal per display point. `[0, 0, 0]` marks a point whose surface has no single
/// normal there (a crease), or that was not found on it: its shading comes from the mesh.
///
/// `display` must be a tessellation of `source`. `checkpoint` is asked before each face and
/// stops the work with its error.
pub fn display_normals(source: &str, display: &BrepDisplay, mut checkpoint: impl FnMut() -> Result<()>)
    -> Result<Vec<[f32; 3]>> {
    struct Context<'a> { checkpoint: &'a mut dyn FnMut() -> Result<()>, refused: Option<Error> }
    unsafe extern "C" fn ask(context: *mut c_void) -> c_int {
        // SAFETY: the pointer is the `Context` below, live for this synchronous call.
        let context = unsafe { &mut *context.cast::<Context<'_>>() };
        match catch_unwind(AssertUnwindSafe(|| (context.checkpoint)())) {
            Ok(Ok(())) => 0,
            Ok(Err(error)) => { context.refused = Some(error); 1 }
            Err(_) => { context.refused = Some(Error::Invalid("display normal checkpoint panic")); 1 }
        }
    }
    let count = display.points.len();
    let mut normals = Vec::new();
    normals.try_reserve_exact(count).map_err(|_| Error::Budget("display normals"))?;
    normals.resize(count, [0f32; 3]);
    if count == 0 || display.triangles.is_empty() { return Ok(normals); }
    let mut context = Context { checkpoint: &mut checkpoint, refused: None };
    let mut message = [0 as c_char; 512];
    // SAFETY: every pointer covers the stated number of elements for this synchronous call, and
    // arrays of numbers have no padding. The callee checks all offsets before use.
    let status = unsafe {
        om9_occt_display_normals(source.as_ptr(), source.len(), display.points.as_ptr().cast(), count,
            display.triangles.as_ptr().cast(), display.triangles.len(), normals.as_mut_ptr().cast(),
            ask, (&mut context as *mut Context<'_>).cast(), message.as_mut_ptr(), message.len() as c_int)
    };
    if let Some(error) = context.refused { return Err(error); }
    if status != 0 {
        return Err(Error::Io(unsafe { std::ffi::CStr::from_ptr(message.as_ptr()) }.to_string_lossy().into_owned()));
    }
    Ok(normals)
}

/// Memory of [`display_normals`] for `points` display points: the result, and the working copy.
pub fn display_normals_bytes(points: usize) -> Result<(u64, u64)> {
    let result = Usage::array::<[f32; 3]>(points)?.bytes;
    let scratch = Usage::array::<[f64; 12]>(points)?.bytes;
    Ok((result, scratch))
}
