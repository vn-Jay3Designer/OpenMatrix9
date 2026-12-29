// SPDX-License-Identifier: LGPL-2.1-or-later
//! Curves found on exact objects (Section, Intersection, Silhouette, Project, Pull), in world
//! coordinates.
use crate::KernelError;
use om9_core::{
    budget::Limits,
    geometry::{Curve, NurbsCurve, Point3, Transform},
};
use std::ffi::{CStr, c_char, c_int, c_void};

type Sink = unsafe extern "C" fn(*mut c_void, c_int, *const f64, *const f64, usize, *const f64, usize) -> c_int;

type At = unsafe extern "C" fn(*const c_void, f64, *mut f64) -> c_int;

unsafe extern "C" {
    fn om9_occt_objects_intersection(
        a: *const u8, a_length: usize, a_placement: *const f64,
        b: *const u8, b_length: usize, b_placement: *const f64,
        sink: Sink, context: *mut c_void, message: *mut c_char, capacity: c_int,
    ) -> c_int;
    fn om9_occt_object_section(
        source: *const u8, length: usize, placement: *const f64, origin: *const f64, normal: *const f64,
        sink: Sink, context: *mut c_void, message: *mut c_char, capacity: c_int,
    ) -> c_int;
    fn om9_occt_object_silhouette(
        source: *const u8, length: usize, placement: *const f64, eye: *const f64, towards: *const f64,
        perspective: c_int, tolerance: f64,
        sink: Sink, context: *mut c_void, message: *mut c_char, capacity: c_int,
    ) -> c_int;
    fn om9_occt_object_drawing(
        source: *const u8, length: usize, placement: *const f64, eye: *const f64, towards: *const f64,
        perspective: c_int, what: c_int, tolerance: f64,
        sink: Sink, context: *mut c_void, message: *mut c_char, capacity: c_int,
    ) -> c_int;
    fn om9_occt_object_pull(
        source: *const u8, length: usize, placement: *const f64, at: At, curve: *const c_void,
        breaks: *const f64, break_count: usize, smooth_loop: c_int, tolerance: f64,
        sink: Sink, context: *mut c_void, message: *mut c_char, capacity: c_int,
    ) -> c_int;
    fn om9_occt_object_closest(
        source: *const u8, length: usize, placement: *const f64, point: *const f64,
        sink: Sink, context: *mut c_void, message: *mut c_char, capacity: c_int,
    ) -> c_int;
}

/// An object as its B-Rep source and where it stands.
#[derive(Clone, Copy)]
pub struct Placed<'a> {
    pub source: &'a str,
    pub placement: Transform,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub curves: Vec<Curve>,
    /// Where the objects only touch.
    pub points: Vec<Point3>,
}

struct Capture<'a> {
    limits: &'a Limits,
    found: Found,
    error: Option<String>,
}

unsafe extern "C" fn receive(
    context: *mut c_void, degree: c_int, poles: *const f64, weights: *const f64, count: usize,
    knots: *const f64, knot_count: usize,
) -> c_int {
    // SAFETY: `run` passes a live capture and the bridge passes live arrays of these lengths.
    let capture = unsafe { &mut *context.cast::<Capture<'_>>() };
    let taken = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), String> {
        if (capture.found.curves.len() + capture.found.points.len()) as u64 >= capture.limits.max_outputs
            || count == 0 || count as u64 > capture.limits.max_points || knot_count as u64 > capture.limits.max_nodes {
            return Err("too many curves".to_owned());
        }
        let coordinates = unsafe { std::slice::from_raw_parts(poles, count * 3) };
        let points: Vec<Point3> = coordinates.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
        if degree == 0 {
            capture.found.points.extend(points);
            return Ok(());
        }
        let degree = usize::try_from(degree).map_err(|_| "curve degree")?;
        let knots = unsafe { std::slice::from_raw_parts(knots, knot_count) }.to_vec();
        let domain = [*knots.get(degree).ok_or("curve knots")?, *knots.get(count).ok_or("curve knots")?];
        let curve = NurbsCurve {
            degree, poles: points, weights: unsafe { std::slice::from_raw_parts(weights, count) }.to_vec(),
            knots, domain, periodic: false, reversed: false, seam: None,
        };
        curve.validate(capture.limits).map_err(|e| e.to_string())?;
        capture.found.curves.push(Curve::Nurbs(curve));
        Ok(())
    })).unwrap_or_else(|_| Err("curve callback".to_owned()));
    match taken {
        Ok(()) => 0,
        Err(error) => { capture.error = Some(error); 1 }
    }
}

fn run(limits: &Limits, call: impl FnOnce(*mut c_void, *mut c_char, c_int) -> c_int) -> Result<Found, KernelError> {
    let mut capture = Capture { limits, found: Found::default(), error: None };
    let mut message = [0 as c_char; 512];
    let status = call((&raw mut capture).cast(), message.as_mut_ptr(), message.len() as c_int);
    if let Some(error) = capture.error { return Err(KernelError::InvalidInput(error)); }
    // SAFETY: the bridge ends its message with a NUL.
    let text = || unsafe { CStr::from_ptr(message.as_ptr()) }.to_string_lossy().into_owned();
    match status {
        0 => Ok(capture.found),
        1 => Err(KernelError::InvalidInput(text())),
        _ => Err(KernelError::Failure(text())),
    }
}

fn rows(placement: Transform) -> [f64; 12] {
    std::array::from_fn(|i| placement.0[i / 4][i % 4])
}

/// The curves two objects share, and the points where they only touch.
pub fn intersection(a: Placed, b: Placed, limits: &Limits) -> Result<Found, KernelError> {
    let (at, bt) = (rows(a.placement), rows(b.placement));
    // SAFETY: every array is live for the synchronous call.
    run(limits, |context, message, capacity| unsafe {
        om9_occt_objects_intersection(a.source.as_ptr(), a.source.len(), at.as_ptr(), b.source.as_ptr(), b.source.len(),
            bt.as_ptr(), receive, context, message, capacity)
    })
}

/// The section of an object with the plane through `origin` across `normal`.
pub fn section(object: Placed, origin: Point3, normal: Point3, limits: &Limits) -> Result<Found, KernelError> {
    let at = rows(object.placement);
    // SAFETY: as above.
    run(limits, |context, message, capacity| unsafe {
        om9_occt_object_section(object.source.as_ptr(), object.source.len(), at.as_ptr(), origin.as_ptr(), normal.as_ptr(),
            receive, context, message, capacity)
    })
}

/// The outline of an object seen along `towards`; from `eye` in a perspective view.
pub fn silhouette(object: Placed, eye: Point3, towards: Point3, perspective: bool, tolerance_mm: f64, limits: &Limits)
    -> Result<Found, KernelError> {
    let at = rows(object.placement);
    // SAFETY: as above.
    run(limits, |context, message, capacity| unsafe {
        om9_occt_object_silhouette(object.source.as_ptr(), object.source.len(), at.as_ptr(), eye.as_ptr(), towards.as_ptr(),
            c_int::from(perspective), tolerance_mm, receive, context, message, capacity)
    })
}

/// What a drawing shows of an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drawing {
    /// Where round faces turn away from the eye.
    Outlines = 0,
    /// Sharp edges and the edges of open surfaces. Seams are not edges.
    Edges = 1,
    /// Edges between faces that run smoothly into each other.
    TangentEdges = 2,
}

/// The curves of an object that a drawing seen as in [`silhouette`] shows.
#[allow(clippy::too_many_arguments)]
pub fn drawing(object: Placed, what: Drawing, eye: Point3, towards: Point3, perspective: bool, tolerance_mm: f64, limits: &Limits)
    -> Result<Vec<Curve>, KernelError> {
    let at = rows(object.placement);
    // SAFETY: as above.
    run(limits, |context, message, capacity| unsafe {
        om9_occt_object_drawing(object.source.as_ptr(), object.source.len(), at.as_ptr(), eye.as_ptr(), towards.as_ptr(),
            c_int::from(perspective), what as c_int, tolerance_mm, receive, context, message, capacity)
    }).map(|found| found.curves)
}

/// `curve` (in the world) dropped onto an object both ways along `direction`: where the wall
/// through the curve cuts it. `reach` is a length that passes the object on both sides.
pub fn projection(object: Placed, curve: &Curve, direction: Point3, reach: f64, limits: &Limits) -> Result<Found, KernelError> {
    let wall = crate::extrusion::side_wall(curve, direction.map(|v| v * 2.0 * reach), crate::creation::DEFAULT_DEFLECTION_MM, limits)
        .map_err(|e| KernelError::InvalidInput(e.to_string()))?;
    let mut placement = Transform::identity();
    for i in 0..3 { placement.0[i][3] = -direction[i] * reach; }
    use om9_core::brep::BrepSourceAccess;
    intersection(object, Placed { source: wall.source(), placement }, limits)
}

/// The point of an object closest to `point`.
pub fn closest(object: Placed, point: Point3, limits: &Limits) -> Result<Found, KernelError> {
    let at = rows(object.placement);
    // SAFETY: as above.
    run(limits, |context, message, capacity| unsafe {
        om9_occt_object_closest(object.source.as_ptr(), object.source.len(), at.as_ptr(), point.as_ptr(), receive, context,
            message, capacity)
    })
}

/// `curve` (in the world) with every point moved to the closest point of an object. The parts
/// that lie past the object's edges give nothing.
pub fn pull(object: Placed, curve: &Curve, tolerance_mm: f64, limits: &Limits) -> Result<Found, KernelError> {
    struct Source<'a>(&'a Curve, &'a Limits);
    unsafe extern "C" fn at(source: *const c_void, t: f64, out: *mut f64) -> c_int {
        // SAFETY: `pull` passes a live source, the bridge room for three numbers.
        let (source, out) = unsafe { (&*source.cast::<Source<'_>>(), std::slice::from_raw_parts_mut(out, 3)) };
        let point = std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
            om9_core::curve_ops::point_at(source.0, t.clamp(0.0, 1.0), source.1)));
        match point {
            Ok(Ok(p)) => { out.copy_from_slice(&p); 0 }
            _ => 1,
        }
    }
    let input = |e: om9_core::error::Error| KernelError::InvalidInput(e.to_string());
    let breaks = corners(curve, limits).map_err(input)?;
    // A closed curve whose seam is smooth gives a smooth closed curve.
    let smooth_loop = om9_core::curve_ops::is_closed(curve, tolerance_mm, limits).map_err(input)? && {
        let a = om9_core::curve_ops::tangent_at(curve, 0.0, limits).map_err(input)?;
        let b = om9_core::curve_ops::tangent_at(curve, 1.0, limits).map_err(input)?;
        a.iter().zip(&b).map(|(a, b)| a * b).sum::<f64>() > 1.0 - 1e-6
    };
    let place = rows(object.placement);
    let source = Source(curve, limits);
    // SAFETY: as above.
    run(limits, |context, message, capacity| unsafe {
        om9_occt_object_pull(object.source.as_ptr(), object.source.len(), place.as_ptr(), at, (&raw const source).cast(),
            breaks.as_ptr(), breaks.len(), c_int::from(smooth_loop), tolerance_mm, receive, context, message, capacity)
    })
}

/// The fractions of a curve between which it is smooth, ends included.
fn corners(curve: &Curve, limits: &Limits) -> om9_core::error::Result<Vec<f64>> {
    let mut out = vec![0.0];
    match curve {
        Curve::Polycurve { segments, reversed } => {
            let n = segments.len();
            for i in 0..n {
                let k = if *reversed { n - 1 - i } else { i };
                for t in corners(&segments[k], limits)?.windows(2) {
                    out.push((i as f64 + if *reversed { 1.0 - t[0] } else { t[1] }) / n as f64);
                }
            }
        }
        Curve::Nurbs(n) if n.seam.is_none() => {
            let size = n.domain[1] - n.domain[0];
            for (i, &knot) in n.knots.iter().enumerate() {
                let full = n.knots[i..].iter().take_while(|k| (**k - knot).abs() < 1e-12).count() >= n.degree;
                if full && knot > n.domain[0] + 1e-9 * size && knot < n.domain[1] - 1e-9 * size {
                    let t = (knot - n.domain[0]) / size;
                    out.push(if n.reversed { 1.0 - t } else { t });
                }
            }
            out.push(1.0);
        }
        _ => out.push(1.0),
    }
    out.sort_by(f64::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    Ok(out)
}
