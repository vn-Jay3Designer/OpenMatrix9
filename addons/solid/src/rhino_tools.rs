// SPDX-License-Identifier: LGPL-2.1-or-later
//! Rhino 5 Slab, MakeHole and Rib. A solid stays an exact closed solid: the add-on makes exact
//! tool bodies and the host cuts or joins them ([`SolidEdit`]). Only an object that is a mesh
//! already gets the mesh Boolean.
//!
//! - **Slab**: Select curve, Side to offset (Distance, ThroughPoint, BothSides), Height: the
//!   curve offset in the CPlane (mitered corners), the band between the curve and its offset
//!   extruded.
//! - **MakeHole**: closed curves and the solid, then the depth point or Enter to cut through
//!   (Direction X / Y / Z / NormalToCurve / CPlaneNormal, BothSides, DeleteInput).
//! - **Rib**: planar curves and the boundary, Offset InCurvePlane / NormalToCurvePlane,
//!   Distance, Mode Straight / Tapered with DraftAngle: the curve thickened and run on to the
//!   boundary.
use super::*;
use om9_addon_abi::session::{Raise, SolidEdit, cross, norm, unit};
use om9_addon_geom::exact::Nc;
use om9_addon_geom::ribbon::{self, Ring};

/// The smooth pieces of a selected curve, exact when the host knows the curve exactly.
pub(crate) fn pieces(s: &Selected) -> Result<Vec<Nc>, String> {
    s.exact
        .as_ref()
        .and_then(Nc::from_geo)
        .or_else(|| Nc::from_geo(&om9_addon_geom::deform::smooth_with_corners(&s.points, s.closed, 25.0)?))
        .or_else(|| Nc::from_geo(&Geo::Polyline { points: s.points.clone(), closed: s.closed }))
        .map(|c| c.smooth_pieces())
        .filter(|p| !p.is_empty())
        .ok_or_else(|| "a curve is too short".to_owned())
}

/// Whether the host keeps the object as an exact body.
pub(crate) fn exact_body(s: &Selected) -> bool {
    s.kind == "brep"
}

/// The prism of a closed planar curve from `a` to `b` along `dir`.
pub(crate) fn exact_prism(s: &Selected, dir: Vec3, a: f64, b: f64) -> Result<Geo, String> {
    let ring = pieces(s)?;
    let (_, n) = ribbon::plane_of(&ring).ok_or("the curve is not planar")?;
    if dot(n, dir).abs() < 1e-6 {
        return Err("the direction lies in the plane of the curve".into());
    }
    let low = ribbon::shifted(&[ring], scale(dir, a));
    let high = ribbon::shifted(&low, scale(dir, b - a));
    ribbon::solid(&low, &high, n).ok_or_else(|| "the curve is not planar".to_owned())
}

/// The CPlane as a 2D frame: to (x, y, height) and back.
struct Flat {
    o: Vec3,
    x: Vec3,
    y: Vec3,
    n: Vec3,
}

impl Flat {
    fn of(e: &Event) -> Flat {
        Flat { o: e.plane.origin, x: unit(e.plane.x), y: unit(e.plane.y), n: e.plane.normal() }
    }
    fn to2(&self, p: Vec3) -> [f64; 2] {
        let d = sub(p, self.o);
        [dot(d, self.x), dot(d, self.y)]
    }
    fn h(&self, p: Vec3) -> f64 {
        dot(sub(p, self.o), self.n)
    }
    fn to3(&self, q: [f64; 2], h: f64) -> Vec3 {
        add(add(add(self.o, scale(self.x, q[0])), scale(self.y, q[1])), scale(self.n, h))
    }
}

fn clean(pts: &[[f64; 2]], closed: bool) -> Vec<[f64; 2]> {
    let mut v: Vec<[f64; 2]> = Vec::new();
    for p in pts {
        if v.last().is_none_or(|q: &[f64; 2]| (q[0] - p[0]).hypot(q[1] - p[1]) > 1e-9) {
            v.push(*p);
        }
    }
    if closed && v.len() > 2 {
        let (a, b) = (v[0], v[v.len() - 1]);
        if (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9 {
            v.pop();
        }
    }
    v
}

fn area2(p: &[[f64; 2]]) -> f64 {
    (0..p.len()).map(|i| {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        a[0] * b[1] - b[0] * a[1]
    }).sum::<f64>() / 2.0
}

/// A 2D polyline offset by `d` to its left (negative: right), with mitered corners (the
/// miter capped at four times the distance, as a sharp spike would be).
pub(crate) fn offset2(p: &[[f64; 2]], closed: bool, d: f64) -> Vec<[f64; 2]> {
    let n = p.len();
    let left = |a: [f64; 2], b: [f64; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = dx.hypot(dy).max(1e-300);
        [-dy / l, dx / l]
    };
    (0..n)
        .map(|i| {
            let prev = if i > 0 { Some(left(p[i - 1], p[i])) } else if closed { Some(left(p[n - 1], p[0])) } else { None };
            let next = if i + 1 < n { Some(left(p[i], p[i + 1])) } else if closed { Some(left(p[n - 1], p[0])) } else { None };
            let m = match (prev, next) {
                (Some(a), Some(b)) => {
                    let s = [a[0] + b[0], a[1] + b[1]];
                    let l = s[0].hypot(s[1]);
                    if l < 1e-12 {
                        a
                    } else {
                        let u = [s[0] / l, s[1] / l];
                        let c = (u[0] * a[0] + u[1] * a[1]).max(0.25);
                        [u[0] / c, u[1] / c]
                    }
                }
                (Some(a), None) | (None, Some(a)) => a,
                (None, None) => [0.0, 0.0],
            };
            [p[i][0] + m[0] * d, p[i][1] + m[1] * d]
        })
        .collect()
}

/// The nearest place on a 2D polyline to `q`: distance and which side (left > 0).
fn nearest2(p: &[[f64; 2]], closed: bool, q: [f64; 2]) -> (f64, f64) {
    let n = p.len();
    let segs = if closed { n } else { n - 1 };
    let mut best = (f64::MAX, 1.0);
    for i in 0..segs {
        let (a, b) = (p[i], p[(i + 1) % n]);
        let ab = [b[0] - a[0], b[1] - a[1]];
        let l2 = (ab[0] * ab[0] + ab[1] * ab[1]).max(1e-300);
        let t = (((q[0] - a[0]) * ab[0] + (q[1] - a[1]) * ab[1]) / l2).clamp(0.0, 1.0);
        let c = [a[0] + ab[0] * t, a[1] + ab[1] * t];
        let d = (q[0] - c[0]).hypot(q[1] - c[1]);
        if d < best.0 {
            let side = ab[0] * (q[1] - a[1]) - ab[1] * (q[0] - a[0]);
            best = (d, if side >= 0.0 { 1.0 } else { -1.0 });
        }
    }
    best
}

/// The slab's base region in the CPlane: (outline, holes).
fn slab_region(p: &[[f64; 2]], closed: bool, d: f64, both: bool) -> (Vec<[f64; 2]>, Vec<Vec<[f64; 2]>>) {
    let (a, b) = if both { (offset2(p, closed, d.abs()), offset2(p, closed, -d.abs())) } else { (p.to_vec(), offset2(p, closed, d)) };
    if closed {
        if area2(&a).abs() >= area2(&b).abs() { (a, vec![b]) } else { (b, vec![a]) }
    } else {
        let mut out = a;
        out.extend(b.into_iter().rev());
        (out, Vec::new())
    }
}

/// Rhino 5 Slab: Select curve, Side to offset (Distance, ThroughPoint, BothSides), Height.
pub(crate) fn slab(e: &Event) -> Reply {
    let f = Flat::of(e);
    let flow = Flow::new("Slab")
        .select_prompt("Select curve")
        .point("Side to offset")
        .value("Height", e.number("sl_height", 1.0))
        .num("Distance", e.number("sl_distance", 1.0))
        .toggle("ThroughPoint", false)
        .toggle("BothSides", false);
    let curve = || -> Result<(&Selected, Vec<[f64; 2]>, f64), String> {
        let c = curves(e).into_iter().next().ok_or("select a curve")?;
        let p = clean(&c.points.iter().map(|q| f.to2(*q)).collect::<Vec<_>>(), c.closed);
        if p.len() < 2 {
            return Err("the curve is too short".into());
        }
        let base = c.points.iter().map(|q| f.h(*q)).sum::<f64>() / c.points.len() as f64;
        Ok((c, p, base))
    };
    // The signed offset from the side point.
    let offset = |c: &Collected, side: Vec3| -> Result<f64, String> {
        let (s, p, _) = curve()?;
        let (d, sign) = nearest2(&p, s.closed, f.to2(side));
        let dist = if c.yes(&flow, "ThroughPoint") { d } else { c.num(&flow, "Distance") };
        if dist <= 0.0 {
            return Err("the distance must be more than 0".into());
        }
        Ok(sign * dist)
    };
    let exact = |c: &Collected, side: Vec3, height: f64| -> Result<Geo, String> {
        let (s, _, base) = curve()?;
        let d = offset(c, side)?;
        if height.abs() < 1e-12 {
            return Err("the height must not be 0".into());
        }
        // The curve laid flat at its own height above the CPlane.
        let mut flat = pieces(s)?;
        for q in flat.iter_mut().flat_map(|c| &mut c.points) {
            let p = om9_addon_geom::exact::euclid(*q);
            let down = scale(f.n, base - f.h(p));
            for i in 0..3 {
                q[i] += down[i] * q[3];
            }
        }
        let rings = ribbon::band(&flat, s.closed, f.n, if c.yes(&flow, "BothSides") { -d } else { 0.0 }, d)?;
        let top = ribbon::shifted(&rings, scale(f.n, height));
        ribbon::solid(&rings, &top, f.n).ok_or_else(|| "the offset crosses itself".to_owned())
    };
    let make = |c: &Collected, side: Vec3, height: f64| -> Result<Mesh, String> {
        let (s, p, base) = curve()?;
        let d = offset(c, side)?;
        if height.abs() < 1e-12 {
            return Err("the height must not be 0".into());
        }
        let (outline, holes) = slab_region(&p, s.closed, d, c.yes(&flow, "BothSides"));
        let o3: Vec<Vec3> = outline.iter().map(|q| f.to3(*q, base)).collect();
        let h3: Vec<Vec<Vec3>> = holes.iter().map(|h| h.iter().map(|q| f.to3(*q, base)).collect()).collect();
        shapes::prism(&o3, &h3, scale(f.n, height)).ok_or_else(|| "the offset crosses itself".to_owned())
    };
    let height_of = |c: &Collected, k: usize| -> Option<f64> {
        match c.answers.get(k)? {
            om9_addon_geom::cmd::Answer::Number(v) => Some(*v),
            om9_addon_geom::cmd::Answer::Point(q) => {
                let base = curve().ok()?.2;
                Some(f.h(*q) - base)
            }
            _ => None,
        }
    };
    flow.step(
        e,
        &|c, hover| {
            let geo = match (c.p(0), hover) {
                (None, Some(side)) => offset(c, side).ok().and_then(|d| {
                    let (s, p, base) = curve().ok()?;
                    let (outline, holes) = slab_region(&p, s.closed, d, c.yes(&flow, "BothSides"));
                    let mut g = vec![om9_addon_geom::cmd::closed_polyline(outline.iter().map(|q| f.to3(*q, base)).collect())];
                    g.extend(holes.iter().map(|h| om9_addon_geom::cmd::closed_polyline(h.iter().map(|q| f.to3(*q, base)).collect())));
                    Some(g)
                }),
                (Some(side), Some(h)) => {
                    let base = curve().map(|x| x.2).unwrap_or(0.0);
                    make(c, side, f.h(h) - base).ok().map(|m| m.wire())
                }
                _ => None,
            };
            Show { geo: geo.unwrap_or_default(), ..Default::default() }
        },
        &|c| {
            let side = c.p(0).ok_or("pick the side")?;
            let h = height_of(c, 1).ok_or("the height")?;
            let m = make(c, side, h)?;
            let v = m.volume().abs();
            let mut body = exact(c, side, h)?;
            if let Geo::Brep { display, .. } = &mut body {
                *display = Some(Box::new(solid_geo(m, "Slab")));
            }
            Ok(Reply::finish(vec![body]).say(format!("Slab: height {} mm, volume {} mm³", fmt(h.abs()), fmt(v))))
        },
    )
}

/// Möller–Trumbore: distance along `dir` (> 0) to the triangle, if hit.
fn ray_hit(o: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f64> {
    let (e1, e2) = (sub(b, a), sub(c, a));
    let pv = cross(dir, e2);
    let det = dot(e1, pv);
    if det.abs() < 1e-14 {
        return None;
    }
    let inv = 1.0 / det;
    let tv = sub(o, a);
    let u = dot(tv, pv) * inv;
    if !(-1e-12..=1.0 + 1e-12).contains(&u) {
        return None;
    }
    let qv = cross(tv, e1);
    let v = dot(dir, qv) * inv;
    if v < -1e-12 || u + v > 1.0 + 1e-12 {
        return None;
    }
    let t = dot(e2, qv) * inv;
    (t > 1e-9).then_some(t)
}

/// Nearest hit of a ray on a mesh (distance along `dir`).
pub(crate) fn cast_mesh(m: &SelectedMesh, o: Vec3, dir: Vec3) -> Option<f64> {
    cast(m, o, dir)
}

/// Nearest hit of a ray on a mesh.
fn cast(m: &SelectedMesh, o: Vec3, dir: Vec3) -> Option<f64> {
    m.triangles
        .iter()
        .filter_map(|t| ray_hit(o, dir, m.vertices[t[0] as usize], m.vertices[t[1] as usize], m.vertices[t[2] as usize]))
        .min_by(|a, b| a.total_cmp(b))
}

/// The two selections of Rhino's Rib and MakeHole: first the curves, then the surface or
/// polysurface they work on; then the command goes on with both. Selected together before
/// the command (Matrix's way) they are taken at once.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct TwoPicks {
    curves: Vec<Selected>,
    target: Option<Selected>,
    curves_done: bool,
    ready: bool,
    inner: serde_json::Value,
}

fn two_picks(e: &Event, prompts: [&str; 2], run: fn(&Event) -> Reply) -> Reply {
    let mut st: TwoPicks = load(e);
    if !st.ready {
        for s in &e.selection {
            if s.kind == "curve" {
                if !st.curves_done && st.curves.iter().all(|c| c.id != s.id) {
                    st.curves.push(s.clone());
                }
            } else if s.mesh.as_ref().is_some_and(|m| !m.triangles.is_empty()) {
                st.target = Some(s.clone());
            }
        }
        if !st.curves.is_empty() && matches!(e.input, Input::Start | Input::Enter) {
            st.curves_done = true;
        }
        st.ready = st.curves_done && st.target.is_some();
    }
    let started = !st.ready || st.inner.is_null();
    if !st.ready {
        let step = usize::from(st.curves_done);
        let mut r = Reply::ask(prompts[step], save(&st)).want(Want::Objects);
        r.pick = [vec!["curve"], vec!["surface", "polysurface", "mesh"]][step].iter().map(|k| (*k).to_owned()).collect();
        return match e.input {
            Input::Enter if step == 0 || !e.selection.iter().any(|s| s.kind == "curve") => r.refuse(prompts[step]),
            Input::Start | Input::Selection | Input::Hover { .. } | Input::Enter => r,
            _ => r.refuse(prompts[step]),
        };
    }
    let mut ev = e.clone();
    ev.selection = st.curves.iter().cloned().chain(st.target.clone()).collect();
    ev.state = st.inner.clone();
    if started {
        ev.input = Input::Start;
    }
    let mut r = run(&ev);
    st.inner = r.state.take();
    r.state = save(&st);
    r
}

pub(crate) fn make_hole(e: &Event) -> Reply {
    two_picks(e, ["Select closed curves for the hole. Press Enter when done", "Select a surface or polysurface to put the hole in"], make_hole_in)
}

pub(crate) fn rib(e: &Event) -> Reply {
    two_picks(e, ["Select planar curves to rib. Press Enter when done", "Select a boundary object"], rib_to)
}

/// Rhino 5 MakeHole: closed curves and the solid, then the depth point (Enter: through).
/// Direction X / Y / Z / NormalToCurve / CPlaneNormal; BothSides; DeleteInput.
fn make_hole_in(e: &Event) -> Reply {
    let flow = Flow::new("Make Hole")
        .select_prompt("Select closed curves and the surface or polysurface")
        .value("Depth point. Press Enter to cut through", 0.0)
        .choice("Direction", &["CPlaneNormal", "NormalToCurve", "X", "Y", "Z"], "CPlaneNormal")
        .toggle("BothSides", false)
        .toggle("DeleteInput", false);
    let make = |c: &Collected, depth_pt: Option<Vec3>, typed: Option<f64>| -> Result<Reply, String> {
        let objs = solids(e);
        let s = objs.first().ok_or("select the solid")?;
        let sm = s.mesh.as_ref().unwrap();
        let holes: Vec<&Selected> = curves(e).into_iter().filter(|c| c.closed).collect();
        if holes.is_empty() {
            return Err("select closed curves".into());
        }
        let both = c.yes(&flow, "BothSides");
        let mut cuts = Vec::new();
        for h in &holes {
            let dir = match c.opt(&flow, "Direction") {
                "X" => [1.0, 0.0, 0.0],
                "Y" => [0.0, 1.0, 0.0],
                "Z" => [0.0, 0.0, 1.0],
                "NormalToCurve" => shapes::loop_plane(&h.points).map(|x| x.1).ok_or("the curve is not planar")?,
                _ => {
                    // Seen from the side, the CPlane normal runs along the curve's plane and
                    // cannot cut: the curve's own normal does.
                    let n = e.plane.normal();
                    match shapes::loop_plane(&h.points) {
                        Some((_, own)) if dot(own, n).abs() < 1e-6 => own,
                        _ => n,
                    }
                }
            };
            let o = h.points[0];
            // From the curve along the direction: to the depth point, by the typed depth, or
            // through (both ways, the whole solid).
            let depth = match (depth_pt, typed) {
                (Some(q), _) => Some(dot(sub(q, o), dir)),
                // A typed depth goes into the solid, whichever way the direction points.
                (None, Some(d)) if d != 0.0 => Some(if d > 0.0 && !faces_solid(sm, &h.points, dir) && faces_solid(sm, &h.points, scale(dir, -1.0)) { -d } else { d }),
                _ => None,
            };
            let (a, b) = match depth {
                Some(d) if both => (-d.abs(), d.abs()),
                Some(d) => (d.min(0.0), d.max(0.0)),
                None => {
                    // Past the solid on both sides, wherever the curve is.
                    let at = (0..8).map(|i| dot(sub([s.bbox[i & 1][0], s.bbox[i >> 1 & 1][1], s.bbox[i >> 2][2]], o), dir));
                    let (lo, hi) = at.fold((0.0f64, 0.0f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
                    (lo - 1.0, hi + 1.0)
                }
            };
            if b - a < 1e-9 {
                return Err("the depth must not be 0".into());
            }
            cuts.push((*h, dir, a, b));
        }
        let mut r = if exact_body(s) {
            let cut = cuts.iter().map(|(h, dir, a, b)| exact_prism(h, *dir, *a, *b)).collect::<Result<_, _>>()?;
            let mut r = Reply::finish(Vec::new());
            r.edits.push(SolidEdit { id: s.id.clone(), cut, ..Default::default() });
            r
        } else {
            let mut result = to_mesh(sm);
            let before = result.volume();
            for (h, dir, a, b) in &cuts {
                let mut start: Vec<Vec3> = h.points.iter().map(|p| add(*p, scale(*dir, *a))).collect();
                if start.len() > 1 && dist(start[0], *start.last().unwrap()) < 1e-9 {
                    start.pop();
                }
                let cutter = shapes::prism(&start, &[], scale(*dir, b - a)).ok_or("the curve is not planar")?;
                result = csg::boolean(&result, &cutter, Op::Difference);
            }
            if (before - result.volume()).abs() <= 1e-9 * before.abs().max(1.0) {
                return Err("the hole does not reach the solid".into());
            }
            finish_replace(&s.id, result, Vec::new(), String::new())
        };
        r.messages = vec![format!("Make Hole: {} holes", holes.len())];
        if c.yes(&flow, "DeleteInput") {
            r.delete = holes.iter().map(|h| h.id.clone()).collect();
        }
        Ok(r)
    };
    flow.step(
        e,
        &|_, _| Show::default(),
        &|c| match c.answers.first() {
            Some(om9_addon_geom::cmd::Answer::Point(q)) => make(c, Some(*q), None),
            Some(om9_addon_geom::cmd::Answer::Number(v)) => make(c, None, Some(*v)),
            _ => make(c, None, None),
        },
    )
}

/// Whether the solid lies ahead of a closed curve along `dir`.
fn faces_solid(m: &SelectedMesh, ring: &[Vec3], dir: Vec3) -> bool {
    let mid = scale(ring.iter().fold([0.0; 3], |a, &p| add(a, p)), 1.0 / ring.len() as f64);
    std::iter::once(mid)
        .chain(ring.iter().step_by((ring.len() / 16).max(1)).map(|p| add(scale(*p, 0.99), scale(mid, 0.01))))
        .any(|p| cast(m, p, dir).is_some_and(|t| t > 1e-6))
}

/// Rhino 5 Rib: planar curves and the boundary; Offset InCurvePlane (the curve is the rib
/// seen from above: it is thickened in its plane and run on along the plane's normal to the
/// boundary) or NormalToCurvePlane (seen from the side: run on in its plane, against the
/// CPlane normal, to the boundary, and thickened across its plane); Distance (thickness);
/// Mode Straight / Tapered with DraftAngle (the walls lean out by the angle).
fn rib_to(e: &Event) -> Reply {
    let flow = Flow::new("Rib")
        .select_prompt("Select planar curves to rib and the boundary")
        .confirm("Press Enter to make the rib, or change an option")
        .choice("Offset", &["InCurvePlane", "NormalToCurvePlane"], "InCurvePlane")
        .num("Distance", e.number("rb_distance", 1.0))
        .choice("Mode", &["Straight", "Tapered"], "Straight")
        .num("DraftAngle", e.number("rb_draft_angle", 0.0));
    let make = |c: &Collected| -> Result<(String, Vec<Raise>), String> {
        let objs = solids(e);
        let bound = objs.first().ok_or("select the boundary surface or polysurface")?;
        let bm = bound.mesh.as_ref().unwrap();
        let t = c.num(&flow, "Distance");
        if t <= 0.0 {
            return Err("the distance must be more than 0".into());
        }
        let draft = if c.opt(&flow, "Mode") == "Tapered" { c.num(&flow, "DraftAngle").to_radians() } else { 0.0 };
        if draft.abs() >= 89f64.to_radians() {
            return Err("the draft angle must be under 89 degrees".into());
        }
        let in_plane = c.opt(&flow, "Offset") == "InCurvePlane";
        let mut out = Vec::new();
        for cv in curves(e) {
            let line = pieces(cv)?;
            // A straight curve has no plane of its own: seen from above it lies in the CPlane;
            // seen from the side, in the upright plane through it.
            let pn = ribbon::plane_of(&line).map(|p| p.1).unwrap_or_else(|| {
                let n = e.plane.normal();
                let along = unit(sub(*cv.points.last().unwrap(), cv.points[0]));
                let side = cross(along, n);
                let upright = if in_plane { cross(side, along) } else { side };
                if norm(side) < 1e-9 { unit(e.plane.x) } else { unit(upright) }
            });
            let (start, end): (Vec<Ring>, Vec<Ring>);
            let axis;
            if in_plane {
                // Thickened in its plane, then on along the normal to the boundary.
                start = ribbon::band(&line, cv.closed, pn, t / 2.0, -t / 2.0)?;
                let (dir, reach) = way_to(bm, &start.iter().flat_map(|r| ribbon::samples(r, 32)).collect::<Vec<_>>(), pn)?;
                let grow = reach * draft.tan();
                if t / 2.0 + grow <= 0.0 {
                    return Err("the draft angle closes the rib before it reaches the boundary".into());
                }
                let wide = ribbon::band(&line, cv.closed, pn, t / 2.0 + grow, -t / 2.0 - grow)?;
                end = ribbon::shifted(&wide, scale(dir, reach));
                axis = pn;
            } else {
                // Run on in its own plane to the boundary, then thickened across it.
                if cv.closed {
                    return Err("a rib seen from the side needs an open curve".into());
                }
                let n = e.plane.normal();
                let down = sub(n, scale(pn, dot(n, pn)));
                if norm(down) < 1e-9 {
                    return Err("the curve lies flat on the construction plane: use Offset=InCurvePlane".into());
                }
                let near: Vec<Vec3> = [-0.5, 0.5].iter().flat_map(|k| ribbon::samples(&line, 32).into_iter().map(move |p| add(p, scale(pn, k * t)))).collect();
                let (dir, reach) = way_to(bm, &near, unit(down))?;
                let sheet = ribbon::swept(&line, scale(dir, reach));
                start = ribbon::shifted(&[sheet], scale(pn, -t / 2.0));
                if draft != 0.0 {
                    return Err("DraftAngle needs Offset=InCurvePlane".into());
                }
                end = ribbon::shifted(&start, scale(pn, t));
                axis = pn;
                let along = |by: Vec3| [-0.5, 0.5].iter().map(|k| ribbon::samples(&ribbon::shifted(std::slice::from_ref(&line), add(by, scale(pn, k * t)))[0], 64)).collect::<Vec<_>>();
                out.push(Raise {
                    tool: ribbon::solid(&start, &end, axis).ok_or("the rib outline crosses itself")?,
                    from: along([0.0; 3]),
                    to: along(scale(dir, reach)),
                });
                continue;
            }
            out.push(Raise {
                tool: ribbon::solid(&start, &end, axis).ok_or("the curve crosses itself")?,
                from: start.iter().map(|r| ribbon::samples(r, 64)).collect(),
                to: end.iter().map(|r| ribbon::samples(r, 64)).collect(),
            });
        }
        if out.is_empty() {
            return Err("select planar curves".into());
        }
        Ok((bound.id.clone(), out))
    };
    flow.step(
        e,
        &|c, _| Show {
            geo: make(c)
                .map(|(_, ribs)| ribs.into_iter().flat_map(|r| r.from.into_iter().chain(r.to)).map(|points| Geo::Polyline { points, closed: false }).collect())
                .unwrap_or_default(),
            ..Default::default()
        },
        &|c| {
            let (id, raise) = make(c)?;
            let msg = format!("Rib: {} ribs", raise.len());
            let bound = solids(e).into_iter().find(|s| s.id == id).ok_or("select the boundary surface or polysurface")?;
            if bound.kind == "mesh" {
                // A mesh boundary: the straight rib joined to it by the mesh Boolean.
                let mut m = to_mesh(bound.mesh.as_ref().unwrap());
                for r in &raise {
                    let Geo::Brep { faces, .. } = &r.tool else { return Err("the rib outline crosses itself".into()) };
                    m = csg::boolean(&m, &ribbon::mesh_of(faces).ok_or("the rib outline crosses itself")?, Op::Union);
                }
                return Ok(finish_replace(&id, m, Vec::new(), msg));
            }
            let mut r = Reply::finish(Vec::new()).say(msg);
            r.edits.push(SolidEdit { id, raise, ..Default::default() });
            Ok(r)
        },
    )
}

/// The way (`dir` or against it) from points to the solid, and how far to go for all of them
/// to be inside it.
fn way_to(m: &SelectedMesh, points: &[Vec3], dir: Vec3) -> Result<(Vec3, f64), String> {
    let middle = scale(points.iter().fold([0.0; 3], |a, &p| add(a, p)), 1.0 / points.len().max(1) as f64);
    let reach = |dir: Vec3| -> Option<f64> {
        let mut far = 0.0f64;
        for p in points {
            // On the edge of the boundary counts as over it, whichever way the last digit falls.
            let inner = add(*p, scale(sub(middle, *p), 1e-6));
            let (p, hit) = cast(m, *p, dir).map(|t| (*p, t)).or_else(|| cast(m, inner, dir).map(|t| (inner, t)))?;
            // Into a solid, or well past an open surface.
            let past = cast(m, add(p, scale(dir, hit)), dir).map_or(1.0, |thick| 0.5 * thick.min(1.0).max(1e-3));
            far = far.max(hit + past);
        }
        Some(far)
    };
    let back = scale(dir, -1.0);
    match (reach(dir), reach(back)) {
        (Some(a), Some(b)) => Ok(if a <= b { (dir, a) } else { (back, b) }),
        (Some(a), None) => Ok((dir, a)),
        (None, Some(b)) => Ok((back, b)),
        _ if points.iter().any(|p| cast(m, *p, dir).or_else(|| cast(m, *p, back)).is_some()) => Err("part of the rib does not reach the boundary".into()),
        _ => Err("the curve does not face the boundary".into()),
    }
}

/// Whether the part that `h` takes out stands on its face instead of going into the body.
pub(crate) fn is_boss(m: &SelectedMesh, h: &om9_addon_geom::holes::Hole) -> bool {
    let Geo::Brep { faces, .. } = &h.plug else { return false };
    // A point inside the plug, just off the face: along the mouth's normal, on the plug's side.
    let mouth = scale(h.outline.iter().fold([0.0; 3], |a, &p| add(a, p)), 1.0 / h.outline.len() as f64);
    let side: f64 = faces
        .iter()
        .flat_map(|f| match f {
            Geo::Trimmed { loops, .. } => loops.iter().flatten().filter_map(|c| om9_addon_geom::eval_geo(c, 0.5)).collect(),
            _ => Vec::new(),
        })
        .map(|p| dot(sub(p, mouth), h.normal))
        .max_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(0.0);
    // From just beside the mouth's edge (inside the outline) look along the normal.
    let edge = h.outline[0];
    let p = add(add(scale(edge, 0.98), scale(mouth, 0.02)), scale(h.normal, side.signum() * 1e-3 * side.abs().max(1e-3)));
    // Inside the body when a ray leaves it an odd number of times.
    let dir = unit([0.3123, 0.7341, 0.6031]);
    let hits = m
        .triangles
        .iter()
        .filter(|t| ray_hit(p, dir, m.vertices[t[0] as usize], m.vertices[t[1] as usize], m.vertices[t[2] as usize]).is_some())
        .count();
    hits % 2 == 1
}

/// Rhino 5 hole tools, "Select a hole": the hole whose edge is nearest the click — a loop of
/// the planar face clicked on (or next to) that is not the face's outer edge. The loop comes
/// back as points round it (on the face).
pub(crate) fn pick_hole(m: &SelectedMesh, click: Vec3) -> Option<Vec<Vec3>> {
    let w = shapes::weld(&to_mesh(m), 1e-7);
    let tri_n = |t: usize| {
        let tr = w.triangles[t];
        shapes::tri_normal(w.vertices[tr[0] as usize], w.vertices[tr[1] as usize], w.vertices[tr[2] as usize])
    };
    let size = w.vertices.iter().fold(0.0f64, |s, v| s.max(v[0].abs()).max(v[1].abs()).max(v[2].abs())).max(1.0);
    // Distance from the click to each triangle.
    let tri_dist = |t: usize| -> f64 {
        let tr = w.triangles[t];
        let (a, b, c) = (w.vertices[tr[0] as usize], w.vertices[tr[1] as usize], w.vertices[tr[2] as usize]);
        let n = tri_n(t);
        let foot = sub(click, scale(n, dot(sub(click, a), n)));
        let inside = [(a, b), (b, c), (c, a)].iter().all(|(x, y)| dot(cross(sub(*y, *x), sub(foot, *x)), n) >= -1e-12);
        if inside {
            return dot(sub(click, a), n).abs();
        }
        [(a, b), (b, c), (c, a)]
            .iter()
            .map(|(x, y)| {
                let ab = sub(*y, *x);
                let t = (dot(sub(click, *x), ab) / dot(ab, ab).max(1e-300)).clamp(0.0, 1.0);
                dist(click, add(*x, scale(ab, t)))
            })
            .fold(f64::MAX, f64::min)
    };
    let mut near: Vec<(f64, usize)> = (0..w.triangles.len()).map(|t| (tri_dist(t), t)).collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    let reach = near.first()?.0 + 0.05 * size;
    let mut tried = std::collections::HashSet::new();
    for &(d, seed) in near.iter().take_while(|x| x.0 <= reach) {
        if tried.contains(&seed) {
            continue;
        }
        // The planar face through the seed: every triangle in its plane facing the same way
        // (by plane, not by shared edges: boolean results leave T-junctions).
        let n0 = tri_n(seed);
        let off0 = dot(w.vertices[w.triangles[seed][0] as usize], n0);
        let face: Vec<usize> = (0..w.triangles.len())
            .filter(|t| dot(tri_n(*t), n0) > 1.0 - 1e-9 && w.triangles[*t].iter().all(|v| (dot(w.vertices[*v as usize], n0) - off0).abs() < 1e-7))
            .collect();
        tried.extend(face.iter().copied());
        let _ = d;
        // Its edge loops: edges used once within the face, chained. Boolean results can
        // leave T-junctions (a vertex in the middle of a neighbour's edge): edges are split at
        // the face's vertices lying on them first, so inner edges cancel.
        let fverts: Vec<u32> = {
            let mut v: Vec<u32> = face.iter().flat_map(|t| w.triangles[*t]).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let split = |a: u32, b: u32| -> Vec<u32> {
            let (pa, pb) = (w.vertices[a as usize], w.vertices[b as usize]);
            let ab = sub(pb, pa);
            let l2 = dot(ab, ab);
            let mut on: Vec<(f64, u32)> = fverts
                .iter()
                .filter(|v| **v != a && **v != b)
                .filter_map(|v| {
                    let p = w.vertices[*v as usize];
                    let t = dot(sub(p, pa), ab) / l2.max(1e-300);
                    (t > 1e-9 && t < 1.0 - 1e-9 && dist(p, add(pa, scale(ab, t))) < 1e-7).then_some((t, *v))
                })
                .collect();
            on.sort_by(|x, y| x.0.total_cmp(&y.0));
            std::iter::once(a).chain(on.into_iter().map(|x| x.1)).chain(std::iter::once(b)).collect()
        };
        let mut count = std::collections::HashMap::<(u32, u32), (u32, u32)>::new();
        for &t in &face {
            let tr = w.triangles[t];
            for k in 0..3 {
                let chain = split(tr[k], tr[(k + 1) % 3]);
                for seg in chain.windows(2) {
                    let (a, b) = (seg[0], seg[1]);
                    let key = (a.min(b), a.max(b));
                    if count.remove(&key).is_none() {
                        count.insert(key, (a, b));
                    }
                }
            }
        }
        let mut next: std::collections::HashMap<u32, u32> = count.values().map(|(a, b)| (*a, *b)).collect();
        let mut loops: Vec<Vec<u32>> = Vec::new();
        while let Some((&start, _)) = next.iter().next() {
            let mut lp = vec![start];
            let mut cur = start;
            while let Some(nx) = next.remove(&cur) {
                if nx == start {
                    break;
                }
                lp.push(nx);
                cur = nx;
            }
            // Drop points in the middle of straight runs.
            let k = lp.len();
            let lp: Vec<u32> = (0..k)
                .filter(|i| {
                    let (p, q, r) = (w.vertices[lp[(i + k - 1) % k] as usize], w.vertices[lp[*i] as usize], w.vertices[lp[(i + 1) % k] as usize]);
                    norm(cross(sub(q, p), sub(r, q))) > 1e-9 * (dist(p, q) * dist(q, r)).max(1e-300).sqrt().max(1e-12)
                })
                .map(|i| lp[i])
                .collect();
            if lp.len() >= 3 {
                loops.push(lp);
            }
        }
        if loops.len() < 2 {
            continue;
        }
        // The outer edge encloses the most area; the rest are holes.
        let area = |lp: &[u32]| -> f64 {
            let mut s = [0.0; 3];
            for i in 0..lp.len() {
                let (p, q) = (w.vertices[lp[i] as usize], w.vertices[lp[(i + 1) % lp.len()] as usize]);
                s = add(s, cross(p, q));
            }
            dot(s, n0).abs() / 2.0
        };
        let outer = (0..loops.len()).max_by(|a, b| area(&loops[*a]).total_cmp(&area(&loops[*b])))?;
        let loop_dist = |lp: &[u32]| -> f64 {
            (0..lp.len())
                .map(|i| {
                    let (p, q) = (w.vertices[lp[i] as usize], w.vertices[lp[(i + 1) % lp.len()] as usize]);
                    let ab = sub(q, p);
                    let t = (dot(sub(click, p), ab) / dot(ab, ab).max(1e-300)).clamp(0.0, 1.0);
                    dist(click, add(p, scale(ab, t)))
                })
                .fold(f64::MAX, f64::min)
        };
        let best = (0..loops.len()).filter(|i| *i != outer).min_by(|a, b| loop_dist(&loops[*a]).total_cmp(&loop_dist(&loops[*b])))?;
        if loop_dist(&loops[best]) <= 0.05 * size {
            return Some(loops[best].iter().map(|i| w.vertices[*i as usize]).collect());
        }
    }
    None
}
