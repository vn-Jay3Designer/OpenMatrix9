// SPDX-License-Identifier: LGPL-2.1-or-later
//! Clayoo primitives as Matrix 9 builds them (M9 addendum pp. 31–38): the command opens its
//! panel at once with the sizes and the segment counts, the viewport shows the smooth result
//! with its quad cage, a click moves it (Position), Enter / OK adds it, Esc cancels. The cage
//! lies in the active CPlane.
//!
//! - Box: Size X/Y/Z, Segments X/Y/Z (sitting on the CPlane, centred on Position).
//! - Plane: Size X/Y, Segments X/Y.
//! - Sphere: Radius, Sides, Segments Z; Quad (box topology, Segments Z follows Sides) or
//!   Polygonal (rings with three-sided faces at the poles).
//! - Cylinder: Radius, Height, Sides, Segments Z, Top / Bottom cap Polygonal, Ngon or None.
//! - Cone: Radius, Top Radius (> 0: truncated), Height, Sides, Segments, caps.
//! - Torus: Radius, Tube Radius, Sides, Segments.
//!
//! The typed sizes are the sizes of the smooth surface that is shown and made (Rhino 8 too
//! fixed its SubD sphere to the typed radius as a bug): a sphere of radius 5 is 10 mm across, not the
//! 8.4 mm a cage on the 5 mm sphere smooths down to. Round primitives (sphere, cylinder,
//! cone, torus) get a cage whose smooth surface passes through the points laid out on the
//! typed shape ([`interpolated`]); box and plane a cage whose smooth surface just fills the
//! typed box ([`fitted`]).
use super::*;
use std::f64::consts::PI;

/// Panel values of a primitive (prefix per command).
fn prefix(cmd: &str) -> &'static str {
    match cmd {
        BOX => "cbx",
        PLANE => "cpl",
        SPHERE => "csp",
        CYLINDER => "ccy",
        CONE => "ccn",
        _ => "cto",
    }
}

fn int(e: &Event, key: &str, default: f64, lo: f64, hi: f64) -> usize {
    e.number(key, default).round().clamp(lo, hi) as usize
}

fn len(e: &Event, key: &str, default: f64) -> f64 {
    e.number(key, default).clamp(0.01, 1000.0)
}

/// A ring of `sides` points of radius `r` at height `z` in frame `f`.
fn ring(f: &Frame, r: f64, z: f64, sides: usize) -> Vec<Vec3> {
    (0..sides)
        .map(|i| {
            let a = TAU * i as f64 / sides as f64;
            f.point([r * a.cos(), r * a.sin(), z])
        })
        .collect()
}

/// Closes the ring of points `first .. first + n` with a cap: one n-gon (`ngon`), quads
/// round a centre point (`polygonal`, an odd count ends with one triangle) or nothing.
/// `up`: the cap faces the frame's +Z.
pub(crate) fn cap(p: &mut Poly, first: u32, n: u32, centre: Vec3, kind: &str, up: bool) {
    let idx = |i: u32| first + i % n;
    match kind {
        "none" => {}
        "ngon" => {
            let mut f: Vec<u32> = (0..n).map(idx).collect();
            if !up {
                f.reverse();
            }
            p.faces.push(f);
        }
        _ => {
            p.verts.push(centre);
            let c = (p.verts.len() - 1) as u32;
            let mut i = 0;
            while i < n {
                let mut f = if i + 2 <= n {
                    vec![idx(i), idx(i + 1), idx(i + 2), c]
                } else {
                    vec![idx(i), idx(i + 1), c]
                };
                if !up {
                    f.reverse();
                }
                p.faces.push(f);
                i += 2;
            }
        }
    }
}

/// Cylinder or cone cage: `rows` segments up, caps as asked (a point tip when `top` is 0).
pub fn tube_cage(f: &Frame, r: f64, top: f64, h: f64, sides: usize, rows: usize, caps: [&str; 2]) -> Poly {
    let pointed = top < 1e-6;
    let mut rings: Vec<Vec<Vec3>> =
        (0..=rows).map(|k| { let t = k as f64 / rows as f64; ring(f, r + (top - r) * t, h * t, sides) }).collect();
    if pointed {
        rings.pop();
    }
    let mut p = subd::grid(&rings, false, true);
    let n = sides as u32;
    cap(&mut p, 0, n, f.point([0.0, 0.0, 0.0]), caps[0], false);
    let last = (rings.len() as u32 - 1) * n;
    if pointed {
        p.verts.push(f.point([0.0, 0.0, h]));
        let tip = (p.verts.len() - 1) as u32;
        for i in 0..n {
            p.faces.push(vec![last + i, last + (i + 1) % n, tip]);
        }
    } else {
        cap(&mut p, last, n, f.point([0.0, 0.0, h]), caps[1], true);
    }
    p
}

/// Polygonal sphere: `sides` around, `rows` from pole to pole, three-sided faces at the poles.
pub fn uv_sphere_cage(f: &Frame, r: f64, sides: usize, rows: usize) -> Poly {
    let rings: Vec<Vec<Vec3>> = (1..rows)
        .map(|k| {
            let phi = PI * k as f64 / rows as f64;
            ring(f, r * phi.sin(), -r * phi.cos(), sides)
        })
        .collect();
    let mut p = subd::grid(&rings, false, true);
    let n = sides as u32;
    p.verts.push(f.point([0.0, 0.0, -r]));
    let south = (p.verts.len() - 1) as u32;
    p.verts.push(f.point([0.0, 0.0, r]));
    let north = (p.verts.len() - 1) as u32;
    let last = (rings.len() as u32 - 1) * n;
    for i in 0..n {
        p.faces.push(vec![(i + 1) % n, i, south]);
        p.faces.push(vec![last + i, last + (i + 1) % n, north]);
    }
    p
}

/// Quad sphere: a box cage of `n` faces a side pushed onto the sphere.
pub fn quad_sphere_cage(f: &Frame, r: f64, n: usize) -> Poly {
    let mut c = subd::box_cage([-1.0; 3], [1.0; 3], [n, n, n]);
    for v in &mut c.verts {
        *v = f.point(scale(unit(*v), r));
    }
    c
}

/// The cage moved so its smooth surface passes through the points it was laid out with (on
/// the typed sphere, rings, cap centres, tube): each round, every point moves by how far its
/// limit position still is from where it belongs. The limit position of a cage point is an
/// average of the points around it, so the rounds converge; a smooth shape takes a handful.
pub(crate) fn interpolated(mut p: Poly) -> Poly {
    let target = p.verts.clone();
    let size = target.iter().fold(0.0f64, |m, v| m.max(norm(*v))).max(1.0);
    let none = Sharpness::default();
    for _ in 0..400 {
        // One step makes every face a quad; the cage points stay first, in order.
        let (fine, fs) = sharpen::refine(&p, 1, &none);
        let at = om9_addon_geom::subd::limit::limit_points(&fine, &fs);
        let mut worst = 0.0f64;
        for (i, v) in p.verts.iter_mut().enumerate() {
            let d = sub(target[i], at[i]);
            worst = worst.max(norm(d));
            *v = add(*v, d);
        }
        if worst <= 1e-10 * size {
            break;
        }
    }
    p
}

/// The cage stretched along the frame's axes so its smooth surface spans `size` (an axis of
/// size 0 is left as it is): centred on the frame's X and Y, from the CPlane up along Z.
pub(crate) fn fitted(mut p: Poly, f: &Frame, size: Vec3) -> Poly {
    let none = Sharpness::default();
    // Four steps: the extremes of the surface lie between sample points by well under 0.01 mm.
    let (fine, fs) = sharpen::refine(&p, 4, &none);
    let surface: Vec<Vec3> = om9_addon_geom::subd::limit::limit_points(&fine, &fs).iter().map(|q| f.local(*q)).collect();
    let mut lo = [f64::MAX; 3];
    let mut hi = [f64::MIN; 3];
    for q in &surface {
        for k in 0..3 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    for v in &mut p.verts {
        let mut q = f.local(*v);
        for k in 0..3 {
            let span = hi[k] - lo[k];
            if size[k] > 0.0 && span > 1e-12 {
                let from = if k == 2 { 0.0 } else { -size[k] / 2.0 };
                q[k] = from + (q[k] - lo[k]) * size[k] / span;
            }
        }
        *v = f.point(q);
    }
    p
}

/// Builds the cage of primitive `cmd` from the panel, at `at` in the active CPlane.
pub fn primitive_cage(e: &Event, cmd: &str, at: Vec3) -> (Poly, String, &'static str) {
    let p = prefix(cmd);
    let k = |s: &str| format!("{p}_{s}");
    let f = Frame::new(at, e.plane.normal(), e.plane.x);
    match cmd {
        BOX => {
            let (sx, sy, sz) = (len(e, &k("size_x"), 10.0), len(e, &k("size_y"), 10.0), len(e, &k("size_z"), 10.0));
            let n = [int(e, &k("seg_x"), 2.0, 1.0, 32.0), int(e, &k("seg_y"), 2.0, 1.0, 32.0), int(e, &k("seg_z"), 2.0, 1.0, 32.0)];
            let mut c = subd::box_cage([-sx / 2.0, -sy / 2.0, 0.0], [sx / 2.0, sy / 2.0, sz], n);
            for v in &mut c.verts {
                *v = f.point(*v);
            }
            (fitted(c, &f, [sx, sy, sz]), format!("{} × {} × {} mm, {}×{}×{} segments", fmt(sx), fmt(sy), fmt(sz), n[0], n[1], n[2]), "TSClay Box")
        }
        PLANE => {
            let (sx, sy) = (len(e, &k("size_x"), 10.0), len(e, &k("size_y"), 10.0));
            let (nx, ny) = (int(e, &k("seg_x"), 2.0, 1.0, 64.0), int(e, &k("seg_y"), 2.0, 1.0, 64.0));
            let rows: Vec<Vec<Vec3>> = (0..=nx)
                .map(|i| {
                    (0..=ny)
                        .map(|j| f.point([sx * (i as f64 / nx as f64 - 0.5), sy * (j as f64 / ny as f64 - 0.5), 0.0]))
                        .collect()
                })
                .collect();
            (fitted(subd::grid(&rows, false, false), &f, [sx, sy, 0.0]), format!("{} × {} mm, {}×{} segments", fmt(sx), fmt(sy), nx, ny), "TSClay Plane")
        }
        SPHERE => {
            let r = len(e, &k("radius"), 5.0);
            let sides = int(e, &k("sides"), 8.0, 3.0, 64.0);
            if e.text(&k("mode"), "quad") == "polygonal" {
                let rows = int(e, &k("seg_z"), 4.0, 2.0, 64.0);
                (interpolated(uv_sphere_cage(&f, r, sides, rows)), format!("R {} mm, polygonal, {sides} sides × {rows}", fmt(r)), "TSClay Sphere")
            } else {
                let n = (sides / 4).max(1);
                (interpolated(quad_sphere_cage(&f, r, n)), format!("R {} mm, quad, {n} per side", fmt(r)), "TSClay Sphere")
            }
        }
        CYLINDER | CONE => {
            let r = len(e, &k("radius"), 3.0);
            let h = len(e, &k("height"), 6.0);
            let top = if cmd == CONE { e.number(&k("top_radius"), 0.0).clamp(0.0, 1000.0) } else { r };
            let sides = int(e, &k("sides"), 8.0, 3.0, 64.0);
            let rows = int(e, &k("seg_z"), 2.0, 1.0, 64.0);
            let caps = [e.text(&k("bottom_cap"), "polygonal"), e.text(&k("top_cap"), "polygonal")];
            let label = if cmd == CONE { "TSClay Cone" } else { "TSClay Cylinder" };
            // The widest ring and the height: a cage through the ring points would bulge out
            // round the rims of its caps.
            (fitted(tube_cage(&f, r, top, h, sides, rows, caps), &f, [2.0 * r.max(top), 2.0 * r.max(top), h]), format!("R {} mm, H {} mm, {sides} sides × {rows}", fmt(r), fmt(h)), label)
        }
        _ => {
            let big = len(e, &k("radius"), 8.0);
            let small = len(e, &k("tube_radius"), 1.5).min(big * 0.95);
            let nu = int(e, &k("sides"), 16.0, 3.0, 128.0);
            let nv = int(e, &k("seg"), 8.0, 3.0, 64.0);
            (interpolated(torus_cage(&f, big, small, nu, nv)), format!("R {} mm, tube {} mm, {nu} × {nv}", fmt(big), fmt(small)), "TSClay Torus")
        }
    }
}

/// The panel-driven primitive command.
pub fn clay_primitive(e: &Event) -> Reply {
    let cmd = e.command.as_str();
    let mut at = e
        .state
        .get("at")
        .and_then(|v| serde_json::from_value::<Vec3>(v.clone()).ok())
        .unwrap_or(e.plane.origin);
    if let Input::Point { point } = &e.input {
        at = *point;
    }
    let (p, what, label) = primitive_cage(e, cmd, at);
    let p = finalize(&p);
    if matches!(e.input, Input::Enter) {
        let faces = p.faces.len();
        return Reply::finish(vec![out_geo_sharp(&p, 0, label, &Sharpness::default())])
            .say(format!("{label}: {what}, {faces} cage faces"));
    }
    let smooth = finalize(&sharpen::subdivide(&p, 3, &Sharpness::default()));
    let mut geo = vec![smooth.to_mesh().geo(label, None, None)];
    geo.extend(wire(&p));
    Reply::ask(
        format!("{label}: {what}. Set it in the panel, click to place it (Position), Enter (OK) to create"),
        json!({ "at": at }),
    )
    .want(Want::Point)
    .preview(geo)
}

#[cfg(test)]
mod size_tests {
    use super::*;

    /// The smooth surface's extent along X, Y and Z (deeply refined points on the limit).
    fn extent(p: &Poly) -> ([f64; 3], [f64; 3]) {
        let (fine, fs) = sharpen::refine(p, 5, &Sharpness::default());
        let pts = om9_addon_geom::subd::limit::limit_points(&fine, &fs);
        let mut lo = [f64::MAX; 3];
        let mut hi = [f64::MIN; 3];
        for q in &pts {
            for k in 0..3 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
        (lo, hi)
    }

    #[test]
    fn the_smooth_surface_has_the_typed_sizes() {
        let f = Frame::WORLD;
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        // The widest spot of a cone's rounded base lies between sample points.
        let close = |a: f64, b: f64| (a - b).abs() < 0.01;
        // Sphere r = 5, both kinds: 10 mm across every way (it was 8.4).
        for p in [interpolated(quad_sphere_cage(&f, 5.0, 2)), interpolated(uv_sphere_cage(&f, 5.0, 8, 4))] {
            let (lo, hi) = extent(&p);
            assert!((0..3).all(|k| near(lo[k], -5.0) && near(hi[k], 5.0)), "{lo:?} {hi:?}");
            // And round: every limit point within 1.5 % of the radius.
            let (fine, fs) = sharpen::refine(&p, 4, &Sharpness::default());
            for q in om9_addon_geom::subd::limit::limit_points(&fine, &fs) {
                assert!((norm(q) - 5.0).abs() < 0.075, "{q:?}");
            }
        }
        // Cylinder r = 3, h = 6, every cap kind; cone r = 3, h = 6.
        for caps in ["polygonal", "ngon", "none"] {
            for top in [3.0, 0.0, 1.5] {
                let p = fitted(tube_cage(&f, 3.0, top, 6.0, 8, 2, [caps, caps]), &f, [6.0, 6.0, 6.0]);
                let (lo, hi) = extent(&p);
                assert!(close(lo[0], -3.0) && close(hi[0], 3.0) && close(lo[1], -3.0) && close(hi[1], 3.0), "{caps} {top}: {lo:?} {hi:?}");
                assert!(close(lo[2], 0.0) && close(hi[2], 6.0), "{caps} {top}: {lo:?} {hi:?}");
            }
        }
        // Torus R = 8, tube 1.5: 19 mm across, 3 mm thick.
        let (lo, hi) = extent(&interpolated(torus_cage(&f, 8.0, 1.5, 16, 8)));
        assert!(near(lo[0], -9.5) && near(hi[0], 9.5) && near(lo[2], -1.5) && near(hi[2], 1.5), "{lo:?} {hi:?}");
        // Box 10 × 8 × 6 with 1 and 3 segments; plane 10 × 8.
        for n in [1, 3] {
            let p = fitted(subd::box_cage([-5.0, -4.0, 0.0], [5.0, 4.0, 6.0], [n, n, n]), &f, [10.0, 8.0, 6.0]);
            let (lo, hi) = extent(&p);
            assert!(near(lo[0], -5.0) && near(hi[0], 5.0) && near(lo[1], -4.0) && near(hi[1], 4.0) && near(lo[2], 0.0) && near(hi[2], 6.0), "{n}: {lo:?} {hi:?}");
        }
    }
}
