// SPDX-License-Identifier: LGPL-2.1-or-later
//! Commands that change the shape or the plane of the selected objects, with the steps of
//! Matrix and Rhino 5: Symmetry, Remap to CPlane, Make Down Facing, Bend, Taper, Twist, Stretch,
//! Maelstrom, Soft Move and Set Points.
use super::place::carry;
use super::*;
use om9_addon_abi::session::Plane;
use om9_addon_geom::cmd::Answer;
use om9_addon_geom::flow::Sheet;
use om9_addon_geom::nurbs::Srf;

// ---- planes ----------------------------------------------------------------------------------

/// The objects keep to the clicked viewport's CPlane as they lay to the one they were picked in.
pub fn remap(e: &Event) -> Reply {
    const LABEL: &str = "Remap to CPlane";
    let flow = Flow::new(LABEL).objects_first("Select objects to remap").plain()
        .toggle("Copy", false)
        .choice("CPlane", &["Click", "Top", "Front", "Right"], "Click")
        .point("Click in the viewport whose CPlane to map to");
    let frame = |p: &Plane| Frame::new(p.origin, cross(p.x, p.y), p.x);
    let started: Collected = om9_addon_geom::cmd::load(e);
    let from = started.options.get("_from").and_then(|s| serde_json::from_str::<Plane>(s).ok()).unwrap_or_else(|| e.plane.clone());
    let to = |c: &Collected| {
        let (x, y) = match c.opt(&flow, "CPlane") {
            "Top" => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            "Front" => ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            "Right" => ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            _ => return frame(&e.plane),
        };
        frame(&Plane { origin: [0.0; 3], x, y })
    };
    let finish = |c: &Collected| finish_matrix(frame_matrix(&frame(&from), &to(c), 1.0), c.yes(&flow, "Copy"), format!("{LABEL}: {} objects", c.objects(e).len()));
    let mut r = flow.step(e, &|_, _| Show::default(), &finish);
    if r.done { return r; }
    let c: Collected = serde_json::from_value(r.state.clone()).unwrap_or_default();
    // A plane chosen by name needs no click.
    if c.selected && c.opt(&flow, "CPlane") != "Click" {
        return finish(&c).unwrap_or(r);
    }
    if !started.options.contains_key("_from") {
        r.state["options"]["_from"] = serde_json::to_string(&e.plane).unwrap_or_default().into();
    }
    r
}

/// Turn an object so that the picked face lies at the bottom, flat on the CPlane.
pub fn down_facing(e: &Event) -> Reply {
    const LABEL: &str = "Make Down Facing";
    // Stones have no face to pick: each is turned over about its girdle.
    if !e.selection.is_empty() && e.selection.iter().all(|s| s.gem.is_some()) && matches!(e.input, Input::Enter | Input::Start) {
        let per_object = e.selection.iter().map(|s| {
            let (c, x) = PlacedGem::from_selected(s, e.plane.normal()).map_or((center(s.bbox), e.plane.x), |g| (g.frame.origin, g.frame.x));
            ObjectMatrix { id: s.id.clone(), matrix: rotation(c, x, PI) }
        }).collect();
        return Reply::finish_transform(TransformOp { matrices: Vec::new(), keep_original: false, per_object })
            .say(format!("{LABEL}: {} stones turned over", e.selection.len()));
    }
    let mut start = e.clone();
    if matches!(e.input, Input::Start) { start.selection.clear(); }
    let flow = Flow::new(LABEL).no_selection().plain().surface("Select the face of the object to turn to the bottom");
    flow.step(&start, &|_, _| Show::default(), &|c| {
        let (s, at) = c.surface(e, 0).ok_or("Make Down Facing: the object is no longer selected")?;
        let down = scale(e.plane.normal(), -1.0);
        let (p, n) = match s.exact.as_ref().and_then(|g| Sheet::of(g, at)).map(|sheet| sheet.facing_out(s.mesh.as_ref(), at)) {
            Some(sheet) => {
                let l = at.map_or([0.5, 0.5, 0.0], |p| sheet.local(p));
                let f = sheet.frame(l[0].clamp(0.0, 1.0), l[1].clamp(0.0, 1.0));
                (f.origin, f.z)
            }
            None => {
                let m = s.mesh.as_ref().ok_or("Make Down Facing: select a face")?;
                let at = at.unwrap_or(center(s.bbox));
                m.triangles.iter().filter_map(|t| {
                    let [a, b, c] = t.map(|i| m.vertices[i as usize]);
                    let n = cross(sub(b, a), sub(c, a));
                    let q = om9_addon_geom::sdf::closest_on_triangle(at, a, b, c);
                    (norm(n) > 1e-18).then(|| (dist(at, q), q, unit(n)))
                }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|x| (x.1, x.2)).ok_or("Make Down Facing: select a face")?
            }
        };
        // Faces do not say which side is outside: away from the middle of the object.
        let n = if dot(n, sub(p, center(s.bbox))) < 0.0 { scale(n, -1.0) } else { n };
        let turn = cross(n, down);
        let m = match (norm(turn) > 1e-9, dot(n, down) > 0.0) {
            (true, _) => rotation(p, unit(turn), norm(turn).atan2(dot(n, down))),
            (false, true) => om9_addon_abi::session::IDENTITY,
            (false, false) => rotation(p, e.plane.x, PI),
        };
        let height = dot(sub(p, e.plane.origin), e.plane.normal());
        let m = compose(&translation(scale(down, height)), &m);
        Ok(Reply::finish_transform(TransformOp { matrices: Vec::new(), keep_original: false,
            per_object: vec![ObjectMatrix { id: s.id.clone(), matrix: m }] }).say(format!("{LABEL}: done")))
    })
}

// ---- symmetry --------------------------------------------------------------------------------

/// A curve as control points; lines get enough of them to bend.
fn as_nurbs(g: &Geo) -> Option<Geo> {
    match g {
        Geo::Nurbs { points, .. } if points.len() > 3 => Some(g.clone()),
        Geo::Line { start, end } => Some(Geo::Nurbs { degree: 3, weights: Vec::new(), knots: om9_addon_geom::clamped_uniform(4, 3),
            points: (0..4).map(|i| add(*start, scale(sub(*end, *start), i as f64 / 3.0))).collect() }),
        _ => {
            let pts: Option<Vec<Vec3>> = (0..=16).map(|i| om9_addon_geom::eval_geo(g, i as f64 / 16.0)).collect();
            om9_addon_geom::interpolate(&pts?, 3, false)
        }
    }
}

/// The end of a row of control points (`row[0]` last on the plane) set to meet its mirror image.
fn meet(row: &mut [&mut Vec3], o: Vec3, n: Vec3, smooth: bool) {
    let away = |p: Vec3| dot(sub(p, o), n);
    let end = sub(*row[0], scale(n, away(*row[0])));
    if smooth && row.len() > 2 {
        // The next point straight out from the plane: the curve crosses it at a right angle, and
        // with its image the bend runs on evenly too.
        let h = away(*row[1]);
        let reach = dist(*row[1], *row[0]).max(1e-9);
        *row[1] = add(end, scale(n, if h.abs() > 0.05 * reach { h } else { reach * away(*row[row.len() - 1]).signum() }));
    }
    *row[0] = end;
}

/// Matrix / Rhino: the curve or surface is mirrored and both halves are made to meet smoothly.
pub fn symmetry(e: &Event) -> Reply {
    const LABEL: &str = "Symmetry";
    let flow = Flow::new(LABEL).no_selection().plain().choice("Continuity", &["None", "Position", "Smooth"], "Smooth")
        .object("Select curve end or surface edge")
        .point("Start of symmetry plane")
        .point("End of symmetry plane");
    let plan = |c: &Collected, hover: Option<Vec3>| -> Result<Reply, String> {
        let (s, at) = c.surface(e, 0).ok_or("the object is no longer selected")?;
        let (a, b) = c.p(0).zip(c.p(1).or(hover)).ok_or("the symmetry plane")?;
        let n = unit(cross(sub(b, a), e.plane.normal()));
        if norm(cross(sub(b, a), e.plane.normal())) < 1e-9 { return Err("the two points of the symmetry plane must differ".into()); }
        let flipped = mirror(a, n);
        let mode = c.opt(&flow, "Continuity");
        let near = at.unwrap_or(a);
        let changed = match s.exact.as_ref() {
            _ if mode == "None" => None,
            Some(g @ (Geo::Line { .. } | Geo::Arc { .. } | Geo::Nurbs { .. } | Geo::Polyline { .. })) if !s.closed => {
                let mut g = as_nurbs(g).ok_or("this curve cannot be changed")?;
                if let Geo::Nurbs { points, .. } = &mut g {
                    let first = dist(near, points[0]) <= dist(near, points[points.len() - 1]);
                    let mut row: Vec<&mut Vec3> = points.iter_mut().collect();
                    if !first { row.reverse(); }
                    meet(&mut row, a, n, mode == "Smooth");
                }
                Some(g)
            }
            Some(g @ Geo::Surface { size, .. }) => {
                let srf = Srf::of(g).ok_or("this surface cannot be changed")?;
                let (u, v) = srf.closest_st(near);
                // The edge nearest to the click.
                let edge = [(u, 0), (1.0 - u, 1), (v, 2), (1.0 - v, 3)].into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map_or(0, |x| x.1);
                let [nu, nv] = *size;
                let mut g = g.clone();
                if let Geo::Surface { points, .. } = &mut g {
                    let (across, along) = if edge < 2 { (nu, nv) } else { (nv, nu) };
                    for j in 0..along {
                        let mut row: Vec<(usize, &mut Vec3)> = points.iter_mut().enumerate()
                            .filter(|(k, _)| if edge < 2 { k % nv == j } else { k / nv == j }).collect();
                        if edge % 2 == 1 { row.reverse(); }
                        debug_assert_eq!(row.len(), across);
                        let mut row: Vec<&mut Vec3> = row.into_iter().map(|x| x.1).collect();
                        meet(&mut row, a, n, mode == "Smooth");
                    }
                }
                Some(g)
            }
            _ => return Err("select the end of an open curve or the edge of a surface (Continuity=None mirrors anything)".into()),
        };
        let Some(geo) = changed else {
            return Ok(Reply::finish_transform(TransformOp { matrices: Vec::new(), keep_original: true,
                per_object: vec![ObjectMatrix { id: s.id.clone(), matrix: flipped }] }).say(format!("{LABEL}: mirrored")));
        };
        let image = om9_addon_geom::deform::geo(&geo, &|p| apply(&flipped, p), 1e-9).ok_or("the mirror image")?;
        let mut r = Reply::finish(Vec::new()).say(format!("{LABEL}: mirrored, {}", if mode == "Smooth" { "smooth across the plane" } else { "meeting on the plane" }));
        r.replace.push(Replacement { id: s.id.clone(), geo });
        r.copies.push(Replacement { id: s.id.clone(), geo: image });
        // The image follows the original from now on, as with Rhino's history.
        r.mirrored = Some(flipped);
        Ok(r)
    };
    flow.step(e, &|c, h| match plan(c, h) {
        Ok(r) if c.p(0).is_some() => Show { geo: r.replace.into_iter().chain(r.copies).map(|x| x.geo).collect(),
            transforms: r.transform.map_or(Vec::new(), |t| t.per_object.iter().map(|m| m.matrix).collect()), ..Default::default() },
        _ => Show::default(),
    }, &|c| plan(c, None).map_err(|w| format!("{LABEL}: {w}")))
}

// ---- deformations ----------------------------------------------------------------------------

type Shaping<'a> = Box<dyn Fn(Vec3) -> Vec3 + 'a>;

/// A deformation with Copy and Rigid: `ready(c, hover)` gives the map once enough is known.
fn deforming(e: &Event, label: &str, flow: Flow, ready: &dyn Fn(&Flow, &Collected, Option<Vec3>) -> Option<Shaping<'static>>) -> Reply {
    let flow = flow.toggle("Copy", false).toggle("Rigid", false);
    flow.step(e, &|c, h| match ready(&flow, c, h) {
        Some(f) if !c.yes(&flow, "Rigid") => show_deform(e, &f),
        _ => Show::default(),
    }, &|c| {
        let f = ready(&flow, c, None).ok_or_else(|| format!("{label}: the points lie on each other"))?;
        carry(label, &c.objects(e), c.yes(&flow, "Copy"), c.yes(&flow, "Rigid"), &f)
    })
}

/// The answer given by a click or a number at step `k`.
fn given(c: &Collected, k: usize, hover: Option<Vec3>) -> Option<Answer> {
    c.answers.get(k).cloned().or_else(|| (c.answers.len() == k).then(|| hover.map(Answer::Point)).flatten())
}

/// Bend along the spine `a → b` by `angle` degrees toward `toward` (perpendicular to the
/// spine): the spine becomes an arc of the same length.
pub fn bend_point(p: Vec3, a: Vec3, b: Vec3, toward: Vec3, angle: f64) -> Vec3 {
    let l = dist(a, b);
    let theta = angle.to_radians();
    if l < 1e-12 || theta.abs() < 1e-12 {
        return p;
    }
    let t = unit(sub(b, a));
    let d = unit(sub(toward, scale(t, dot(toward, t))));
    let w = cross(t, d);
    let q = sub(p, a);
    let (s, h, k) = (dot(q, t), dot(q, d), dot(q, w));
    let r = l / theta;
    let phi = s / r;
    let along = (r - h) * phi.sin();
    let up = r - (r - h) * phi.cos();
    add(a, add(add(scale(t, along), scale(d, up)), scale(w, k)))
}

pub fn bend(e: &Event) -> Reply {
    let n = e.plane.normal();
    let flow = Flow::new("Bend").objects_first("Select objects to bend").plain()
        .toggle("LimitToSpine", false).toggle("Symmetric", false)
        .point("Start of spine").point("End of spine")
        .value("Point to bend through, or the angle", 90.0);
    deforming(e, "Bend", flow, &|flow, c, h| {
        let (a, b) = c.p(0).zip(c.p(1))?;
        let l = dist(a, b);
        if l < 1e-9 { return None; }
        let t = unit(sub(b, a));
        let (toward, angle) = match given(c, 2, h)? {
            Answer::Number(v) => (n, v),
            // The end of the spine goes toward the point: a chord turns half as far as its arc.
            Answer::Point(p) => {
                let q = sub(p, a);
                let side = sub(q, scale(t, dot(q, t)));
                if norm(side) < 1e-9 { return None; }
                (unit(side), 2.0 * norm(side).atan2(dot(q, t)).to_degrees())
            }
            _ => return None,
        };
        if norm(cross(toward, t)) < 1e-6 { return None; }
        let (limit, both) = (c.yes(flow, "LimitToSpine"), c.yes(flow, "Symmetric"));
        let half = move |p: Vec3| {
            let s = dot(sub(p, a), t);
            // Before the spine nothing moves; past a limited one it goes straight on.
            if s <= 0.0 { return p; }
            if !limit || s <= l { return bend_point(p, a, b, toward, angle); }
            let at_end = |x: f64| bend_point(add(p, scale(t, l - s + x)), a, b, toward, angle);
            let turned = angle.to_radians();
            let d = unit(sub(toward, scale(t, dot(toward, t))));
            add(at_end(0.0), scale(add(scale(t, turned.cos()), scale(d, turned.sin())), s - l))
        };
        Some(Box::new(move |p| {
            let s = dot(sub(p, a), t);
            if both && s < 0.0 {
                let m = mirror(a, t);
                apply(&m, half(apply(&m, p)))
            } else {
                half(p)
            }
        }))
    })
}

pub fn taper_point(p: Vec3, a: Vec3, b: Vec3, start: f64, end: f64) -> Vec3 {
    taper_by(p, a, b, start, end, None, true)
}

fn taper_by(p: Vec3, a: Vec3, b: Vec3, start: f64, end: f64, flat: Option<Vec3>, infinite: bool) -> Vec3 {
    let l = dist(a, b);
    if l < 1e-12 {
        return p;
    }
    let t = unit(sub(b, a));
    let q = sub(p, a);
    let s = dot(q, t);
    let mut radial = sub(q, scale(t, s));
    let kept = flat.map_or([0.0; 3], |n| { let n = unit(sub(n, scale(t, dot(n, t)))); scale(n, dot(radial, n)) });
    radial = sub(radial, kept);
    let along = if infinite { s / l } else { (s / l).clamp(0.0, 1.0) };
    let k = start + (end - start) * along;
    add(a, add(add(scale(t, s), kept), scale(radial, k)))
}

pub fn taper(e: &Event) -> Reply {
    let n = e.plane.normal();
    let flow = Flow::new("Taper").objects_first("Select objects to taper").plain()
        .toggle("Flat", false).toggle("Infinite", false)
        .point("Start of taper axis").point("End of taper axis")
        .value("Start distance", 1.0).value("End distance", 0.5);
    deforming(e, "Taper", flow, &|flow, c, h| {
        let (a, b) = c.p(0).zip(c.p(1))?;
        if dist(a, b) < 1e-9 { return None; }
        let t = unit(sub(b, a));
        let far = |x: Answer| match x {
            Answer::Number(v) => Some(v),
            Answer::Point(p) => { let q = sub(p, a); Some(norm(sub(q, scale(t, dot(q, t))))) }
            _ => None,
        };
        let (from, to) = (far(given(c, 2, None)?)?, far(given(c, 3, h)?)?);
        if !(from > 1e-9) { return None; }
        let (flat, infinite) = (c.yes(flow, "Flat").then_some(n), c.yes(flow, "Infinite"));
        Some(Box::new(move |p| taper_by(p, a, b, 1.0, to / from, flat, infinite)))
    })
}

pub fn twist_point(p: Vec3, a: Vec3, b: Vec3, angle: f64) -> Vec3 {
    let l = dist(a, b);
    if l < 1e-12 {
        return p;
    }
    let t = unit(sub(b, a));
    let s = dot(sub(p, a), t);
    apply(&rotation(a, t, angle.to_radians() * s / l), p)
}

pub fn twist(e: &Event) -> Reply {
    let flow = Flow::new("Twist").objects_first("Select objects to twist").plain()
        .toggle("Infinite", false)
        .point("Start of twist axis").point("End of twist axis")
        .number("Angle", 90.0);
    deforming(e, "Twist", flow, &|flow, c, _| {
        let (a, b, angle) = (c.p(0)?, c.p(1)?, c.n(0)?);
        let l = dist(a, b);
        if l < 1e-9 { return None; }
        let (t, infinite) = (unit(sub(b, a)), c.yes(flow, "Infinite"));
        Some(Box::new(move |p| {
            let s = dot(sub(p, a), t);
            let along = if infinite { s / l } else { (s / l).clamp(0.0, 1.0) };
            apply(&rotation(a, t, angle.to_radians() * along), p)
        }))
    })
}

pub fn stretch(e: &Event) -> Reply {
    let flow = Flow::new("Stretch").objects_first("Select objects to stretch").plain()
        .point("Start of stretch axis").point("End of stretch axis")
        .value("Point to stretch to, or the factor", 2.0);
    deforming(e, "Stretch", flow, &|_, c, h| {
        let (a, b) = c.p(0).zip(c.p(1))?;
        let l = dist(a, b);
        if l < 1e-9 { return None; }
        let t = unit(sub(b, a));
        let k = match given(c, 2, h)? {
            Answer::Number(v) => v,
            Answer::Point(p) => dot(sub(p, a), t) / l,
            _ => return None,
        };
        // Only what lies between the two points grows; the rest keeps its size.
        Some(Box::new(move |p| add(p, scale(t, dot(sub(p, a), t).clamp(0.0, l) * (k - 1.0)))))
    })
}

/// Turned by the whole angle inside `inner`, not at all beyond `outer`, evenly less between.
pub fn maelstrom_point(p: Vec3, c: Vec3, axis: Vec3, inner: f64, outer: f64, angle: f64) -> Vec3 {
    let q = sub(p, c);
    let n = unit(axis);
    let r = norm(sub(q, scale(n, dot(q, n))));
    let k = ((outer - r) / (outer - inner)).clamp(0.0, 1.0);
    let k = k * k * (3.0 - 2.0 * k);
    if k == 0.0 { p } else { apply(&rotation(c, n, angle.to_radians() * k), p) }
}

pub fn maelstrom(e: &Event) -> Reply {
    let n = e.plane.normal();
    let flow = Flow::new("Maelstrom").objects_first("Select objects for maelstrom").plain()
        .point("Center").value("First radius", 1.0).value("Second radius", 10.0)
        .number("Coil angle", 90.0);
    deforming(e, "Maelstrom", flow, &|_, c, _| {
        let o = c.p(0)?;
        let far = |k: usize| match c.answers.get(k)? {
            Answer::Number(v) => Some(*v),
            Answer::Point(p) => { let q = sub(*p, o); Some(norm(sub(q, scale(n, dot(q, n))))) }
            _ => None,
        };
        let (r0, r1) = (far(1)?, far(2)?);
        let Answer::Number(angle) = *c.answers.get(3)? else { return None };
        // The turn is whole at the first circle and fades to the second, whichever is larger.
        ((r0 - r1).abs() > 1e-9).then(|| -> Shaping<'static> { Box::new(move |p| maelstrom_point(p, o, n, r0, r1, angle)) })
    })
}

/// What the soft move spreads from: how far a point is from it.
type Reach = Box<dyn Fn(Vec3) -> f64>;

fn reach_of(s: &Selected) -> Option<Reach> {
    if let Some(m) = s.mesh.clone().filter(|m| !m.triangles.is_empty()) {
        return Some(Box::new(move |p| m.triangles.iter().map(|t| {
            let [a, b, c] = t.map(|i| m.vertices[i as usize]);
            dist(p, om9_addon_geom::sdf::closest_on_triangle(p, a, b, c))
        }).fold(f64::MAX, f64::min)));
    }
    if s.kind == "point" || s.points.len() < 2 {
        let q = match &s.exact { Some(Geo::Point { point }) => *point, _ => center(s.bbox) };
        return Some(Box::new(move |p| dist(p, q)));
    }
    let mut pts = s.points.clone();
    if s.closed { pts.push(pts[0]); }
    Some(Box::new(move |p| pts.windows(2).map(|w| {
        let d = sub(w[1], w[0]);
        let t = (dot(sub(p, w[0]), d) / dot(d, d).max(1e-300)).clamp(0.0, 1.0);
        dist(p, add(w[0], scale(d, t)))
    }).fold(f64::MAX, f64::min)))
}

/// How much of the move is left at distance `d`: all within `inner`, none from `radius` on.
fn soft_share(d: f64, inner: f64, radius: f64) -> f64 {
    if d >= radius { return 0.0; }
    if d <= inner { return 1.0; }
    let t = (d - inner) / (radius - inner);
    (1.0 - t * t).powi(2)
}

pub fn soft_move(e: &Event) -> Reply {
    const LABEL: &str = "Soft Move";
    const FROM: [&str; 4] = ["Point", "Points", "Curves", "Surfaces"];
    let n = e.plane.normal();
    let mut start = e.clone();
    let mut held: Collected = om9_addon_geom::cmd::load(e);
    // Points, curves or surfaces to move from are picked one after another: each click adds one.
    let from = match &e.input {
        Input::Option { name, value } if name.eq_ignore_ascii_case("From") => {
            let now = FROM.iter().position(|x| held.options.get("From").is_some_and(|v| v == x)).unwrap_or(0);
            match value { Some(v) => FROM.iter().position(|x| x.eq_ignore_ascii_case(v)).unwrap_or(now), None => (now + 1) % FROM.len() }
        }
        _ => FROM.iter().position(|x| held.options.get("From").is_some_and(|v| v == x)).unwrap_or(0),
    };
    if from > 0 && held.selected && held.answers.is_empty() && !matches!(e.input, Input::Option { .. } | Input::Hover { .. }) {
        let ids: Vec<&str> = e.selection.iter().filter(|s| !held.objects.contains(&s.id))
            .filter(|s| match from { 1 => s.kind == "point", 2 => s.kind == "curve", _ => s.mesh.is_some() || matches!(s.exact, Some(Geo::Surface { .. } | Geo::Trimmed { .. })) })
            .map(|s| s.id.as_str()).collect();
        let mut all: Vec<String> = held.options.get("_from").map(|s| s.split(' ').map(str::to_owned).collect()).unwrap_or_default();
        for id in ids { if !all.iter().any(|x| x == id) { all.push(id.into()); } }
        if !all.is_empty() { held.options.insert("_from".into(), all.join(" ")); }
        // Enter goes on, with the base point taken as answered.
        if matches!(e.input, Input::Enter) && !all.is_empty() {
            let at = e.selection.iter().find(|s| s.id == all[0]).map_or([0.0; 3], |s| s.points.first().copied().unwrap_or(center(s.bbox)));
            start.input = Input::Point { point: at };
            start.settings.retain(|k, _| k != om9_addon_abi::session::VIEW_RAY_ORIGIN);
        } else if !matches!(e.input, Input::Enter) {
            start.input = Input::Hover { point: [0.0; 3] };
        }
        start.state = om9_addon_geom::cmd::save(&held);
    }
    let first = ["Point to move from", "Select points to move from. Press Enter when done", "Select curves to move from. Press Enter when done", "Select surfaces to move from. Press Enter when done"][from];
    let flow = Flow::new(LABEL).objects_first("Select objects to soft move").plain()
        .choice("From", &FROM, "Point").num("InnerRadius", 0.0)
        .toggle("Vertical", false).toggle("Copy", false).toggle("LinkAll", false)
        .point(first).value("Radius", 5.0).point("Offset point");
    let map = |c: &Collected, h: Option<Vec3>| -> Option<Shaping<'static>> {
        let a = c.p(0)?;
        let r = match given(c, 1, None)? { Answer::Number(v) => v, Answer::Point(p) => dist(p, a), _ => return None };
        let Answer::Point(to) = given(c, 2, h)? else { return None };
        let by = sub(to, a);
        let by = if c.yes(&flow, "Vertical") { scale(n, dot(by, n)) } else { by };
        // Linked, the radius grows and shrinks with the offset (Radius is for an offset of 1).
        let r = if c.yes(&flow, "LinkAll") { r * norm(by) } else { r };
        if !(r > 1e-9) { return None; }
        let inner = c.num(&flow, "InnerRadius").clamp(0.0, r * 0.999);
        let reach: Vec<Reach> = if from == 0 { vec![Box::new(move |p| dist(p, a))] } else {
            let ids: Vec<&str> = c.options.get("_from")?.split(' ').collect();
            e.selection.iter().filter(|s| ids.contains(&s.id.as_str())).filter_map(reach_of).collect()
        };
        Some(Box::new(move |p| {
            let d = reach.iter().map(|f| f(p)).fold(f64::MAX, f64::min);
            add(p, scale(by, soft_share(d, inner, r)))
        }))
    };
    let mut r = flow.step(&start, &|c, h| map(c, h).map_or_else(Show::default, |f| Show {
        geo: c.objects(e).iter().take(50).filter_map(|s| deformed_preview(s, &f)).collect(), ..Default::default() }), &|c| {
        let f = map(c, None).ok_or("Soft Move: the radius must be more than 0")?;
        carry(LABEL, &c.objects(e), c.yes(&flow, "Copy"), false, &f)
    });
    if !r.done && from > 0 && held.selected && held.answers.is_empty() && r.state["answers"].as_array().is_some_and(Vec::is_empty) {
        r = r.want(Want::Objects).pick(&[["point", "point", "curve", "surface"][from]]);
        if matches!(e.input, Input::Enter) { r = r.refuse(format!("{LABEL}: {}", first)); }
    }
    r
}

pub fn set_points(e: &Event) -> Reply {
    let flow = Flow::new("Set Points").objects_first("Select objects to transform").plain()
        .toggle("SetX", false).toggle("SetY", false).toggle("SetZ", true)
        .choice("AlignTo", &["World", "CPlane"], "World")
        .point("Location for points");
    let f = |c: &Collected, hover: Option<Vec3>| {
        let plane = if c.opt(&flow, "AlignTo") == "World" { Plane::default() } else { e.plane.clone() };
        let to = c.p(0).or(hover).map(|p| plane.local(p));
        let set = [c.yes(&flow, "SetX"), c.yes(&flow, "SetY"), c.yes(&flow, "SetZ")];
        move |p: Vec3| match to {
            Some(t) => {
                let l = plane.local(p);
                let v = |i: usize| if set[i] { t[i] } else { l[i] };
                plane.at(v(0), v(1), v(2))
            }
            None => p,
        }
    };
    flow.step(e, &|c, h| show_deform(e, &f(c, h)), &|c| {
        if !["SetX", "SetY", "SetZ"].iter().any(|o| c.yes(&flow, o)) { return Err("Set Points: turn on X, Y or Z".into()); }
        finish_flat(e, "Set Points", &f(c, None))
    })
}
