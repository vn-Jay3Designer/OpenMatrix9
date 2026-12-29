// SPDX-License-Identifier: LGPL-2.1-or-later
//! Commands that carry objects onto a picked curve or surface, with the steps of Matrix and
//! Rhino 5: Flow Along Curve, Flow Along Surface, Splop, Array Along Curve, Array Along
//! Surface, Array Curve on Surface, Orient on Surface and Orient Perpendicular to Curve.
use super::*;
use om9_addon_geom::nurbs::Srf;
use om9_addon_geom::flow::{Rail, Sheet, Wrap};

use om9_addon_geom::cage::rigid_move;

/// Objects put through `f`: bent with it, or (`rigid`, and stones always) moved as they are.
pub fn carry(label: &str, objects: &[&Selected], copy: bool, rigid: bool, f: &dyn Fn(Vec3) -> Vec3) -> Result<Reply, String> {
    let mut r = Reply::finish(Vec::new());
    let (mut moved, mut skipped) = (Vec::new(), 0);
    for s in objects {
        if rigid || s.gem.is_some() {
            moved.push(ObjectMatrix { id: s.id.clone(), matrix: rigid_move(f, center(s.bbox)) });
            continue;
        }
        match om9_addon_geom::cmd::deformed(s, f) {
            Some(geo) if copy => r.copies.push(Replacement { id: s.id.clone(), geo }),
            Some(geo) => r.replace.push(Replacement { id: s.id.clone(), geo }),
            None => skipped += 1,
        }
    }
    let n = moved.len() + r.copies.len() + r.replace.len();
    if n == 0 {
        return Err(format!("{label}: none of the selected objects can be bent"));
    }
    if !moved.is_empty() {
        r.transform = Some(TransformOp { matrices: Vec::new(), keep_original: copy, per_object: moved });
    }
    let skipped = if skipped > 0 { format!(" ({skipped} skipped)") } else { String::new() };
    Ok(r.say(format!("{label}: {n} objects{skipped}")))
}

fn carry_preview(objects: &[&Selected], rigid: bool, f: &dyn Fn(Vec3) -> Vec3) -> Vec<Geo> {
    objects.iter().take(50).filter_map(|s| {
        if rigid || s.gem.is_some() { return moved_preview(s, &rigid_move(f, center(s.bbox))); }
        if s.mesh.as_ref().is_some_and(|m| m.triangles.len() > 20_000) { return None; }
        deformed_preview(s, f)
    }).collect()
}

/// The option as it is after this event, for flows whose steps depend on it.
fn option_now(e: &Event, name: &str, default: bool) -> bool {
    let c: Collected = om9_addon_geom::cmd::load(e);
    let now = c.options.get(name).map_or(default, |v| v == "Yes");
    match &e.input {
        Input::Option { name: n, value } if n.eq_ignore_ascii_case(name) => value.as_deref().map_or(!now, |v| v.eq_ignore_ascii_case("yes")),
        _ => now,
    }
}

fn placements(label: &str, objects: &[&Selected], ms: &[[f64; 16]], copy: bool, what: &str) -> Result<Reply, String> {
    if objects.is_empty() { return Err(format!("{label}: the objects are no longer selected")); }
    if ms.is_empty() { return Err(format!("{label}: nowhere to put the objects")); }
    let per_object = ms.iter().flat_map(|m| objects.iter().map(move |o| ObjectMatrix { id: o.id.clone(), matrix: *m })).collect();
    Ok(Reply::finish_transform(TransformOp { matrices: Vec::new(), keep_original: copy, per_object })
        .say(format!("{label}: {} {what}", ms.len())))
}

fn placed_preview(objects: &[&Selected], ms: &[[f64; 16]]) -> Show {
    Show { geo: ms.iter().take(400).flat_map(|m| objects.iter().filter_map(move |o| moved_preview(o, m))).collect(), ..Default::default() }
}

fn moved(from: Vec3, to: Vec3) -> [f64; 16] {
    translation(sub(to, from))
}

/// The picked curve as a rail, starting at the end near the click.
fn rail(e: &Event, c: &Collected, k: usize, up: Vec3) -> Result<Rail, String> {
    let (s, t) = c.picked_curve(e, k).ok_or("the curve is no longer selected")?;
    Rail::of(s, !s.closed && t.is_some_and(|t| t > 0.5), up).ok_or_else(|| "the curve has no length".to_owned())
}

/// The picked surface, and the place on it nearest to `at`.
fn sheet<'a>(e: &'a Event, c: &Collected, k: usize) -> Result<(Sheet<'a>, &'a Selected, Option<Vec3>), String> {
    let (s, at) = c.surface(e, k).ok_or("the surface is no longer selected")?;
    let sheet = s.exact.as_ref().and_then(|g| Sheet::of(g, at)).ok_or("select a surface or a face of a solid (this is a mesh)")?;
    Ok((sheet.facing_out(s.mesh.as_ref(), at), s, at))
}

// ---- flow ------------------------------------------------------------------------------------

pub fn flow_along_curve(e: &Event) -> Reply {
    const LABEL: &str = "Flow Along Curve";
    let line = option_now(e, "Line", false);
    let local = option_now(e, "Local", false);
    let mut flow = Flow::new(LABEL).objects_first("Select objects to flow along a curve").plain()
        .toggle("Copy", true).toggle("Rigid", false).toggle("Line", false).toggle("Local", false).toggle("Stretch", false);
    // The tube round the base curve inside which all flows, and the wall in which it dies out.
    if local { flow = flow.num("TubeRadius", 5.0).num("Falloff", 2.0); }
    flow = if line { flow.point("Start of base line").point("End of base line") } else { flow.curve("Base curve - select near one end") };
    let flow = flow.curve("Target curve - select near matching end");
    let map = |c: &Collected| -> Result<Box<dyn Fn(Vec3) -> Vec3>, String> {
        let up = e.plane.normal();
        let base = if line {
            let (a, b) = c.p(0).zip(c.p(1)).ok_or("the base line")?;
            let g = Geo::Line { start: a, end: b };
            Rail::new(&|t| om9_addon_geom::eval_geo(&g, t), false, false, up).ok_or("the base line has no length")?
        } else {
            rail(e, c, 0, up)?
        };
        let k = usize::from(!line);
        let mut target = rail(e, c, k, up)?;
        // Round a closed curve there is no near end: go the way that keeps the objects unmirrored.
        if target.closed && dot(target.frame(0.0).y, base.frame(0.0).y) < 0.0 {
            let (s, _) = c.picked_curve(e, k).ok_or("the target curve")?;
            target = Rail::of(s, true, up).ok_or("the target curve")?;
        }
        let ratio = if c.yes(&flow, "Stretch") { target.length() / base.length() } else { 1.0 };
        let tube = local.then(|| (c.num(&flow, "TubeRadius"), c.num(&flow, "Falloff")));
        if tube.is_some_and(|(r, w)| !(r > 0.0 && w >= 0.0)) { return Err("TubeRadius must be more than 0".into()); }
        Ok(Box::new(move |p| {
            let s = base.closest(p);
            let f = base.frame(s);
            let l = f.local(p);
            let to = target.frame(s * ratio).point([0.0, l[1], l[2]]);
            let Some((r, wall)) = tube else { return to };
            let d = dist(p, f.origin);
            if d <= r { return to; }
            if d >= r + wall { return p; }
            let k = 1.0 - (d - r) / wall;
            add(p, scale(sub(to, p), k * k * (3.0 - 2.0 * k)))
        }))
    };
    flow.step(e, &|_, _| Show::default(), &|c| {
        let f = map(c).map_err(|w| format!("{LABEL}: {w}"))?;
        carry(LABEL, &c.objects(e), c.yes(&flow, "Copy"), c.yes(&flow, "Rigid"), &f)
    })
}

pub fn flow_along_surface(e: &Event) -> Reply {
    const LABEL: &str = "Flow Along Surface";
    let plane = option_now(e, "Plane", false);
    let mut flow = Flow::new(LABEL).objects_first("Select objects to flow along a surface").plain()
        .toggle("Copy", true).toggle("Rigid", false).toggle("Plane", false);
    flow = if plane { flow.point("First corner of base plane").point("Other corner of base plane") }
        else { flow.surface("Base surface - select near a corner") };
    let flow = flow.surface("Target surface - select near matching corner");
    flow.step(e, &|_, _| Show::default(), &|c| {
        let run = || -> Result<Reply, String> {
            let drawn;
            let base = if plane {
                let (a, b) = c.p(0).zip(c.p(1)).ok_or("the base plane")?;
                let (p, q) = (e.plane.local(a), e.plane.local(b));
                let at = |x: f64, y: f64| e.plane.at(x, y, p[2]);
                drawn = Geo::Surface { degree: [1, 1], size: [2, 2], weights: Vec::new(),
                    points: vec![at(p[0], p[1]), at(p[0], q[1]), at(q[0], p[1]), at(q[0], q[1])],
                    knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]] };
                Sheet::of(&drawn, None).ok_or("the base plane has no size")?
            } else {
                let (s, _, at) = sheet(e, c, 0)?;
                s.from_corner(at)
            };
            let (target, _, at) = sheet(e, c, usize::from(!plane))?;
            let target = target.from_corner(at);
            carry(LABEL, &c.objects(e), c.yes(&flow, "Copy"), c.yes(&flow, "Rigid"), &|p| target.point(base.local(p)))
        };
        run().map_err(|w| if w.starts_with(LABEL) { w } else { format!("{LABEL}: {w}") })
    })
}

// ---- places on a surface ---------------------------------------------------------------------

/// Where a click or typed point meets the surface: under the cursor when it was clicked, on the
/// surface already, straight under or over it from the CPlane, else the nearest place.
fn on_surface(e: &Event, sheet: &Sheet, s: &Selected, p: Vec3, sight: Option<(Vec3, Vec3)>) -> Vec3 {
    let place = |q: Vec3| { let l = sheet.local(q); [l[0], l[1], 0.0] };
    let l = sheet.local(p);
    if l[2].abs() < 1e-3 { return [l[0], l[1], 0.0]; }
    let Some(mesh) = s.mesh.as_ref() else { return place(p) };
    let along = |o: Vec3, d: Vec3| Target::new(mesh, scale(d, -1.0)).and_then(|t| t.drop(sub(o, scale(d, 1e5)))).map(|h| h.0);
    let n = e.plane.normal();
    sight.and_then(|(o, d)| along(o, d)).or_else(|| along(p, scale(n, -1.0))).map_or([l[0], l[1], 0.0], place)
}

struct Spot<'a> {
    sheet: &'a Sheet<'a>,
    /// At the place: x, y on the surface, z its normal (turned over by Flip).
    frame: Frame,
}

impl<'a> Spot<'a> {
    fn new(sheet: &'a Sheet<'a>, place: Vec3, x: Vec3, flip: bool, turn: f64) -> Spot<'a> {
        let f = sheet.frame(place[0], place[1]);
        let z = if flip { scale(f.z, -1.0) } else { f.z };
        Spot { sheet, frame: Frame::new(f.origin, z, x).rotated(turn.to_radians()) }
    }
    /// The design wrapped on round the place: `from` is its own frame, `k` its scale.
    fn wrap(&self, objects: &[&Selected], from: &Frame, k: f64, fine: bool) -> Wrap {
        let mut rect = [[0.0f64; 2]; 2];
        for s in objects {
            for i in 0..8 {
                let q = from.local([0, 1, 2].map(|a| s.bbox[i >> a & 1][a]));
                for a in 0..2 {
                    rect[0][a] = rect[0][a].min(q[a] * k);
                    rect[1][a] = rect[1][a].max(q[a] * k);
                }
            }
        }
        Wrap::new(self.sheet, &self.frame, rect, if fine { 40 } else { 12 })
    }
}

pub fn splop(e: &Event) -> Reply {
    const LABEL: &str = "Splop";
    let flow = Flow::new(LABEL).objects_first("Select objects to splop").plain()
        .num("Size", 0.0).num("Rotate", 0.0)
        .toggle("Copy", true).toggle("Rigid", false).toggle("Flip", false)
        .point("Center of reference sphere")
        .value("Radius of reference sphere", 1.0)
        .surface("Surface to splop to")
        .places("Point on surface for the object, Enter when done");
    let radius = |c: &Collected| -> Option<f64> {
        let o = c.p(0)?;
        c.answers.iter().skip(1).find_map(|a| match a {
            om9_addon_geom::cmd::Answer::Number(v) => Some(*v),
            om9_addon_geom::cmd::Answer::Point(p) => Some(dist(*p, o)),
            _ => None,
        }).filter(|r| *r > 1e-9)
    };
    let set = |c: &Collected, hover: Option<Vec3>, use_it: &mut dyn FnMut(&dyn Fn(Vec3) -> Vec3) -> Result<(), String>| -> Result<(), String> {
        let (sheet, s, _) = sheet(e, c, 0)?;
        let r = radius(c).ok_or("the reference sphere has no size")?;
        let from = Frame::new(c.p(0).unwrap(), e.plane.normal(), e.plane.x);
        // The size is the radius the reference sphere gets on the surface.
        let size = c.num(&flow, "Size");
        let k = if size > 0.0 { size / r } else { 1.0 };
        for p in c.places.iter().copied().chain(hover) {
            let sight = c.place_sight(p).or_else(|| e.view_ray());
            let spot = Spot::new(&sheet, on_surface(e, &sheet, s, p, sight), e.plane.x, c.yes(&flow, "Flip"), c.num(&flow, "Rotate"));
            let wrap = spot.wrap(&c.objects(e), &from, k, hover.is_none());
            use_it(&|q| wrap.point(scale(from.local(q), k)))?;
        }
        Ok(())
    };
    flow.step(e, &|c, h| {
        let mut geo = Vec::new();
        if c.answers.len() >= 3 {
            let _ = set(c, h, &mut |f| { geo.extend(carry_preview(&c.objects(e), c.yes(&flow, "Rigid"), f)); Ok(()) });
        }
        Show { geo, ..Default::default() }
    }, &|c| {
        if c.places.is_empty() { return Err(format!("{LABEL}: click a point on the surface first")); }
        let mut all: Option<Reply> = None;
        set(c, None, &mut |f| {
            let r = carry(LABEL, &c.objects(e), c.yes(&flow, "Copy"), c.yes(&flow, "Rigid"), f)?;
            match all.as_mut() {
                None => all = Some(r),
                Some(a) => {
                    a.copies.extend(r.copies);
                    if let (Some(x), Some(y)) = (a.transform.as_mut(), r.transform) { x.per_object.extend(y.per_object); }
                }
            }
            Ok(())
        }).map_err(|w| if w.starts_with(LABEL) { w } else { format!("{LABEL}: {w}") })?;
        all.ok_or_else(|| format!("{LABEL}: nothing placed"))
    })
}

pub fn orient_on_surface(e: &Event) -> Reply {
    const LABEL: &str = "Orient on Surface";
    // Scale and rotation can be shown with the mouse after each place, as in Rhino's dialog.
    let ask = [option_now(e, "PromptScale", false), option_now(e, "PromptRotation", false)];
    let each = 1 + usize::from(ask[0]) + usize::from(ask[1]);
    let before = om9_addon_geom::cmd::load::<Collected>(e);
    let given = before.places.len();
    // A number typed there is the factor or the angle: the point that shows it.
    let typed = match &e.input { Input::Text { text } if given % each > 0 => om9_addon_abi::session::parse_number(text), _ => None };
    let shown;
    let e = if let Some(v) = typed && let Ok((sheet, s, _)) = sheet(e, &before, 0) && let Some((base, toward)) = before.p(0).zip(before.p(1)) {
        let p = before.places[given - given % each];
        let place = on_surface(e, &sheet, s, p, before.place_sight(p));
        let from = Frame::new(base, e.plane.normal(), sub(toward, base));
        let spot = Spot::new(&sheet, place, from.x, option_now(e, "Flip", false), 0.0).frame;
        let scales = ask[0] && given % each == 1;
        if scales && v <= 0.0 { return Reply { state: e.state.clone(), ..Reply::default() }.refuse("the scale must be more than 0"); }
        let (r, a) = if scales { (dist(toward, base) * v, 0.0) } else { (1.0, v.to_radians()) };
        shown = Event { input: Input::Point { point: add(spot.origin, add(scale(spot.x, r * a.cos()), scale(spot.y, r * a.sin()))) }, ..e.clone() };
        &shown
    } else { e };
    let clicked = usize::from(matches!(e.input, Input::Point { .. }));
    let next = match (given + clicked) % each {
        0 => "Point on surface to orient to, Enter when done",
        1 if ask[0] => "Scale: point as far from the place as the reference point should be",
        _ => "Rotation: point the reference point should turn toward",
    };
    let mut flow = Flow::new(LABEL).objects_first("Select objects to orient").plain()
        .num("Scale", 1.0).num("Rotation", 0.0)
        .toggle("PromptScale", false).toggle("PromptRotation", false)
        .toggle("Rigid", true).toggle("Copy", true).toggle("Flip", false).toggle("IgnoreTrims", true)
        .point("Base point")
        .point("Reference point for scaling and rotation")
        .surface("Surface to orient on")
        .places(next);
    flow.each = each;
    let spots = |c: &Collected, hover: Option<Vec3>, use_it: &mut dyn FnMut(&dyn Fn(Vec3) -> Vec3)| -> Result<(), String> {
        let (sheet, s, _) = sheet(e, c, 0)?;
        let (base, toward) = c.p(0).zip(c.p(1)).ok_or("the base point")?;
        // The reference point is the design's x direction.
        let from = Frame::new(base, e.plane.normal(), sub(toward, base));
        let fixed = c.num(&flow, "Scale");
        if !(fixed > 0.0) { return Err("the scale must be more than 0".into()); }
        let all: Vec<Vec3> = c.places.iter().copied().chain(hover).collect();
        for set in all.chunks(each) {
            if hover.is_none() && set.len() < each { break; }
            let p = set[0];
            let sight = c.place_sight(p).or_else(|| e.view_ray());
            let place = on_surface(e, &sheet, s, p, sight);
            if !c.yes(&flow, "IgnoreTrims") && let Some(m) = &s.mesh {
                // Trimmed away: the nearest place that is left lies elsewhere.
                let q = sheet.point(place);
                let d = m.triangles.iter().map(|t| {
                    let [a, b, c] = t.map(|i| m.vertices[i as usize]);
                    dist(q, om9_addon_geom::sdf::closest_on_triangle(q, a, b, c))
                }).fold(f64::MAX, f64::min);
                if d > 0.05 { return Err("that place is trimmed away (IgnoreTrims=Yes allows it)".into()); }
            }
            let mut spot = Spot::new(&sheet, place, from.x, c.yes(&flow, "Flip"), c.num(&flow, "Rotation"));
            let mut k = fixed;
            if ask[0] && let Some(q) = set.get(1) {
                let r = dist(toward, base);
                if r > 1e-9 && dist(*q, spot.frame.origin) > 1e-9 { k = dist(*q, spot.frame.origin) / r; }
            }
            if ask[1] && let Some(q) = set.get(each - 1) {
                let l = spot.frame.local(*q);
                if l[0].hypot(l[1]) > 1e-9 { spot.frame = spot.frame.rotated(l[1].atan2(l[0])); }
            }
            if c.yes(&flow, "Rigid") {
                let m = frame_matrix(&from, &spot.frame, k);
                use_it(&|q| apply(&m, q));
            } else {
                let wrap = spot.wrap(&c.objects(e), &from, k, hover.is_none());
                use_it(&|q| wrap.point(scale(from.local(q), k)));
            }
        }
        Ok(())
    };
    let matrix = |f: &dyn Fn(Vec3) -> Vec3| -> [f64; 16] {
        let o = f([0.0; 3]);
        let (x, y, z) = (sub(f([1.0, 0.0, 0.0]), o), sub(f([0.0, 1.0, 0.0]), o), sub(f([0.0, 0.0, 1.0]), o));
        [x[0], y[0], z[0], o[0], x[1], y[1], z[1], o[1], x[2], y[2], z[2], o[2], 0.0, 0.0, 0.0, 1.0]
    };
    flow.step(e, &|c, h| {
        let mut geo = Vec::new();
        if c.answers.len() >= 3 {
            let (rigid, objects) = (c.yes(&flow, "Rigid"), c.objects(e));
            let _ = spots(c, h, &mut |f| if rigid {
                let m = matrix(f);
                geo.extend(objects.iter().filter_map(|o| moved_preview(o, &m)));
            } else {
                geo.extend(carry_preview(&objects, false, f));
            });
        }
        Show { geo, ..Default::default() }
    }, &|c| {
        if c.places.is_empty() { return Err(format!("{LABEL}: click a point on the surface first")); }
        let (rigid, copy, objects) = (c.yes(&flow, "Rigid"), c.yes(&flow, "Copy"), c.objects(e));
        let (mut ms, mut bent, mut wrong) = (Vec::new(), Vec::new(), None);
        spots(c, None, &mut |f| if rigid { ms.push(matrix(f)) } else {
            match carry(LABEL, &objects, copy, false, f) { Ok(r) => bent.push(r), Err(w) => wrong = Some(w) }
        }).map_err(|w| format!("{LABEL}: {w}"))?;
        if let Some(w) = wrong { return Err(w); }
        if ms.is_empty() && bent.is_empty() { return Err(format!("{LABEL}: the last place still needs its scale or rotation")); }
        if rigid { return placements(LABEL, &objects, &ms, copy, "placed"); }
        let mut all = bent.remove(0);
        for r in bent {
            all.copies.extend(r.copies);
            if let (Some(x), Some(y)) = (all.transform.as_mut(), r.transform) { x.per_object.extend(y.per_object); }
        }
        Ok(all)
    })
}

pub fn orient_perpendicular(e: &Event) -> Reply {
    const LABEL: &str = "Orient Perpendicular to Curve";
    let flow = Flow::new(LABEL).objects_first("Select objects to orient").plain()
        .num("Rotate", 0.0).toggle("Copy", true).toggle("XFlip", false).toggle("YFlip", false)
        .point("Base point")
        .curve("Orientation curve")
        .places("New base point on curve, Enter when done");
    let plan = |c: &Collected, hover: Option<Vec3>| -> Result<Vec<[f64; 16]>, String> {
        let base = c.p(0).ok_or("the base point")?;
        let n = e.plane.normal();
        let rail = rail(e, c, 0, n)?;
        let from = Frame::new(base, n, e.plane.x);
        Ok(c.places.iter().copied().chain(hover).map(|p| {
            // The top of the profile looks away from the curve's inside, its plane stands across.
            let f = rail.frame(rail.closest(p).clamp(0.0, rail.length()));
            let mut to = Frame { origin: f.origin, x: cross(f.z, f.x), y: f.z, z: f.x };
            if c.yes(&flow, "XFlip") { to = Frame { x: scale(to.x, -1.0), z: scale(to.z, -1.0), ..to }; }
            if c.yes(&flow, "YFlip") { to = Frame { y: scale(to.y, -1.0), z: scale(to.z, -1.0), ..to }; }
            frame_matrix(&from, &to.rotated(c.num(&flow, "Rotate").to_radians()), 1.0)
        }).collect())
    };
    flow.step(e, &|c, h| if c.answers.len() >= 2 { placed_preview(&c.objects(e), &plan(c, h).unwrap_or_default()) } else { Show::default() }, &|c| {
        if c.places.is_empty() { return Err(format!("{LABEL}: click a point on the curve first")); }
        let ms = plan(c, None).map_err(|w| format!("{LABEL}: {w}"))?;
        placements(LABEL, &c.objects(e), &ms, c.yes(&flow, "Copy"), "placed")
    })
}

// ---- arrays ----------------------------------------------------------------------------------

/// Even places along a rail: `n` of them, or one every `gap`.
fn stops(rail: &Rail, n: f64, gap: Option<f64>) -> Result<Vec<f64>, String> {
    let l = rail.length();
    let (count, step) = match gap {
        Some(g) if !(g > 1e-6) => return Err("the distance must be more than 0".into()),
        Some(g) => ((l / g + 1e-9).floor() as usize + usize::from(!rail.closed), g),
        None if n < 1.0 => return Err("the number of items must be at least 1".into()),
        None => { let n = n.round() as usize; (n, if rail.closed { l / n as f64 } else { l / (n.max(2) - 1) as f64 }) }
    };
    if count > 10_000 { return Err("more than 10000 items".into()); }
    Ok((0..count.max(1)).map(|i| i as f64 * step).collect())
}

pub fn array_along_curve(e: &Event, label: &str) -> Reply {
    let at_base = option_now(e, "Basepoint", false);
    let mut flow = Flow::new(label).objects_first("Select objects to array").plain()
        .num("Number", 10.0).num("Distance", 1.0)
        .choice("Method", &["Items", "Distance"], "Items")
        .choice("Orientation", &["Freeform", "Roadlike", "NoRotation"], "Freeform")
        .toggle("Basepoint", false).toggle("Preview", true);
    if at_base { flow = flow.point("Base point"); }
    let flow = flow.curve("Select path curve")
        .confirm("Number of items or Distance between them, Enter to array");
    let plan = |c: &Collected| -> Result<Vec<[f64; 16]>, String> {
        let n = e.plane.normal();
        let rail = rail(e, c, 0, n)?;
        let stops = stops(&rail, c.num(&flow, "Number"), (c.opt(&flow, "Method") == "Distance").then(|| c.num(&flow, "Distance")))?;
        let pose = |s: f64| {
            let f = rail.frame(s);
            match c.opt(&flow, "Orientation") {
                "Roadlike" => Frame::new(f.origin, n, f.x),
                "NoRotation" => Frame { origin: f.origin, ..Frame::WORLD },
                _ => f,
            }
        };
        let first = pose(0.0);
        // The first object is where the array starts, unless a base point says what goes there.
        let bring = c.p(0).filter(|_| at_base).map(|p| moved(p, first.origin));
        Ok(stops.iter().skip(usize::from(bring.is_none())).map(|&s| {
            let m = frame_matrix(&first, &pose(s), 1.0);
            bring.map_or(m, |b| compose(&m, &b))
        }).collect())
    };
    flow.step(e, &|c, _| if c.curve(0).is_some() { placed_preview(&c.objects(e), &plan(c).unwrap_or_default()) } else { Show::default() }, &|c| {
        let ms = plan(c).map_err(|w| format!("{label}: {w}"))?;
        placements(label, &c.objects(e), &ms, true, "copies along the curve")
    })
}

pub fn array_along_surface(e: &Event) -> Reply {
    const LABEL: &str = "Array Along Surface";
    let flow = Flow::new(LABEL).objects_first("Select objects to array").plain()
        .point("Base point")
        .value("Normal direction (Enter for the CPlane Z axis)", 0.0)
        .surface("Select target surface")
        .number("Number of elements in U direction", 4.0)
        .number("Number of elements in V direction", 4.0);
    let plan = |c: &Collected| -> Result<Vec<[f64; 16]>, String> {
        let (sheet, ..) = sheet(e, c, 0)?;
        let base = c.p(0).ok_or("the base point")?;
        let up = match c.answers.get(1) {
            Some(om9_addon_geom::cmd::Answer::Point(p)) if dist(*p, base) > 1e-9 => sub(*p, base),
            _ => e.plane.normal(),
        };
        let from = Frame::new(base, up, e.plane.x);
        let counts: Vec<usize> = c.answers.iter().skip(2).filter_map(|a| match a {
            om9_addon_geom::cmd::Answer::Number(v) => Some(v.round().max(0.0) as usize),
            _ => None,
        }).collect();
        let (Some(&nu), Some(&nv)) = (counts.first(), counts.get(1)) else { return Err("the numbers".into()) };
        if nu < 1 || nv < 1 { return Err("the numbers must be at least 1".into()); }
        if nu * nv > 10_000 { return Err("more than 10000 items".into()); }
        let place = |i: usize, n: usize, dir: usize| if sheet.closed(dir) { i as f64 / n as f64 } else { i as f64 / (n.max(2) - 1) as f64 };
        Ok((0..nu).flat_map(|i| (0..nv).map(move |j| (i, j)))
            .map(|(i, j)| frame_matrix(&from, &sheet.frame(place(i, nu, 0), place(j, nv, 1)), 1.0)).collect())
    };
    flow.step(e, &|_, _| Show::default(), &|c| {
        let ms = plan(c).map_err(|w| format!("{LABEL}: {w}"))?;
        placements(LABEL, &c.objects(e), &ms, true, "copies on the surface")
    })
}

pub fn array_curve_on_surface(e: &Event) -> Reply {
    const LABEL: &str = "Array Curve on Surface";
    let flow = Flow::new(LABEL).objects_first("Select objects to array").plain()
        .num("Divide", 0.0).num("Multiple", 0.0)
        .point("Base point")
        .curve("Select path curve near the start")
        .surface("Select target surface")
        .places("Points along the curve, or Divide / Multiple. Enter when done");
    let plan = |c: &Collected, hover: Option<Vec3>| -> Result<Vec<[f64; 16]>, String> {
        let (sheet, ..) = sheet(e, c, 0)?;
        let base = c.p(0).ok_or("the base point")?;
        let n = e.plane.normal();
        let from = Frame::new(base, n, e.plane.x);
        let rail = rail(e, c, 0, n)?;
        let (divide, gap) = (c.num(&flow, "Divide"), c.num(&flow, "Multiple"));
        let at: Vec<f64> = if gap > 0.0 { stops(&rail, 0.0, Some(gap))? }
            else if divide >= 1.0 { stops(&rail, divide, None)? }
            else { c.places.iter().copied().chain(hover).map(|p| rail.closest(p).clamp(0.0, rail.length())).collect() };
        Ok(at.iter().map(|&s| {
            let f = rail.frame(s);
            let l = sheet.local(f.origin);
            let on = sheet.frame(l[0], l[1]);
            frame_matrix(&from, &Frame::new(on.origin, on.z, f.x), 1.0)
        }).collect())
    };
    flow.step(e, &|c, h| if c.answers.len() >= 3 { placed_preview(&c.objects(e), &plan(c, h).unwrap_or_default()) } else { Show::default() }, &|c| {
        let ms = plan(c, None).map_err(|w| format!("{LABEL}: {w}"))?;
        if ms.is_empty() { return Err(format!("{LABEL}: click points along the curve, or set Divide or Multiple")); }
        placements(LABEL, &c.objects(e), &ms, true, "copies along the curve")
    })
}

// ---- Smart Flow ------------------------------------------------------------------------------

fn is_surface(s: &Selected) -> bool {
    s.kind != "curve" && matches!(s.exact, Some(Geo::Surface { .. } | Geo::Trimmed { .. } | Geo::Brep { .. }))
}

/// Ties a flat Base surface to a Destination surface: what lies on the Base appears on the
/// Destination, and keeps following it. Autobase makes the Base from the Destination.
pub fn smart_flow(e: &Event) -> Reply {
    const LABEL: &str = "Smart Flow";
    let auto = option_now(e, "Autobase", false);
    let mut start = e.clone();
    let mut c: Collected = om9_addon_geom::cmd::load(e);
    // One surface selected before the command: the Destination.
    if matches!(e.input, Input::Start) {
        if let [s] = &e.selection[..] && is_surface(s) && !matches!(&s.exact, Some(Geo::Brep { faces, .. }) if faces.len() > 1) { c.options.insert("_dest".into(), s.id.clone()); }
        start.selection.clear();
        start.state = om9_addon_geom::cmd::save(&c);
    }
    let ready = c.options.get("_dest").cloned();
    let mut flow = Flow::new(LABEL).no_selection().plain().toggle("Autobase", false).toggle("Around", true)
        .num("BoundingBoxAddX", 1.0).num("BoundingBoxAddY", 1.0).num("Tolerance", 0.01);
    if !auto { flow = flow.surface("Select the Base surface"); }
    let flow = match (&ready, auto) {
        (None, _) => flow.surface("Select the Destination surface"),
        // Everything is known: the option alone makes the Base.
        (Some(_), true) => flow,
        (Some(_), false) => flow,
    };
    let finish = |c: &Collected| -> Result<Reply, String> {
        let k = usize::from(!auto);
        let dest = match &ready {
            Some(id) => e.selection.iter().find(|s| s.id == *id).ok_or("Smart Flow: the Destination surface is no longer selected")?,
            None => c.surface(e, k).ok_or("Smart Flow: select the Destination surface")?.0,
        };
        let options = om9_addon_abi::session::SmartFlowLink {
            add_x: c.num(&flow, "BoundingBoxAddX").max(0.0), add_y: c.num(&flow, "BoundingBoxAddY").max(0.0),
            tolerance: c.num(&flow, "Tolerance").clamp(1e-4, 0.25), around: c.yes(&flow, "Around"),
        };
        // One surface: a solid has no single side to lay the Base out on.
        let sheet_of = |s: &'_ Selected| s.exact.as_ref().is_some_and(|g| !matches!(g, Geo::Brep { faces, .. } if faces.len() > 1) && Sheet::of(g, None).is_some());
        if !sheet_of(dest) { return Err("Smart Flow: the Destination must be one surface (use Extract Surface to take a face from a solid)".into()); }
        let mut r = Reply::finish(Vec::new());
        let base = if auto {
            let [long, wide] = dest.exact.as_ref().and_then(|g| Sheet::of(g, None)).map(|s| s.sizes()).unwrap_or_default();
            // Flat in Looking Down, in front of the Destination.
            let (x, y) = ((dest.bbox[0][0] + dest.bbox[1][0] - long) / 2.0, dest.bbox[0][1] - 5.0 - wide);
            let at = |i: f64, j: f64| [x + i * long, y + j * wide, 0.0];
            r.create.push(Geo::Surface { degree: [1, 1], size: [2, 2], weights: Vec::new(),
                points: vec![at(0.0, 0.0), at(0.0, 1.0), at(1.0, 0.0), at(1.0, 1.0)],
                knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]] });
            r = r.say(format!("{LABEL}: Base {} × {} mm. Objects on it appear on the Destination", fmt((long * 100.0).round() / 100.0), fmt((wide * 100.0).round() / 100.0)));
            None
        } else {
            let base = c.surface(e, 0).ok_or("Smart Flow: select the Base surface")?.0;
            if base.id == dest.id { return Err("Smart Flow: the Base and the Destination must be two surfaces".into()); }
            if !sheet_of(base) { return Err("Smart Flow: the Base must be one surface".into()); }
            r = r.say(format!("{LABEL}: objects on the Base appear on the Destination"));
            Some(base.id.clone())
        };
        r.smart_flow = Some(om9_addon_abi::session::SmartFlowOp::Link { base, dest: dest.id.clone(), options });
        Ok(r)
    };
    if auto && ready.is_some() && !matches!(e.input, Input::Start) {
        if let Ok(r) = finish(&c) { return r; }
    }
    flow.step(&start, &|_, _| Show::default(), &finish)
}

pub fn smart_flow_rigid(e: &Event) -> Reply {
    let flow = Flow::new("Smart Flow Rigid").objects_first("Select objects on the Base surface to turn rigid on or off");
    flow.step(e, &|_, _| Show::default(), &|c| {
        let ids = c.objects(e).iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        let mut r = Reply::finish(Vec::new()).say(format!("Smart Flow Rigid: {} objects", ids.len()));
        r.smart_flow = Some(om9_addon_abi::session::SmartFlowOp::Rigid { ids });
        Ok(r)
    })
}

pub fn smart_flow_break(e: &Event) -> Reply {
    let flow = Flow::new("Smart Flow Break").no_selection().plain().surface("Select the Flow surface to stop updating");
    flow.step(e, &|_, _| Show::default(), &|c| {
        let dest = c.surface(e, 0).ok_or("Smart Flow Break: select the Destination surface")?.0.id.clone();
        let mut r = Reply::finish(Vec::new()).say("Smart Flow Break: the surface no longer updates. Run Smart Flow with its Base to turn it on again");
        r.smart_flow = Some(om9_addon_abi::session::SmartFlowOp::Break { dest });
        Ok(r)
    })
}

pub fn pull_down(e: &Event) -> Reply {
    const LABEL: &str = "Smart Flow Pull Down Curves";
    let flow = Flow::new(LABEL).no_selection().plain().toggle("Border", false).surface("Select the Flow surface")
        .confirm("Select curves on the Flow surface to pull down, Enter when done");
    let mut r = flow.step(e, &|_, _| Show::default(), &|c| {
        let dest = c.surface(e, 0).ok_or("Smart Flow Pull Down Curves: select the Flow surface")?.0.id.clone();
        let curves: Vec<String> = e.selection.iter().filter(|s| s.kind == "curve").map(|s| s.id.clone()).collect();
        let over = c.surface(e, 0).ok_or("Smart Flow Pull Down Curves: select the Flow surface")?.0;
        // Edges picked with Ctrl+Shift, or all of them with Border.
        let edges: Vec<Geo> = if c.yes(&flow, "Border") {
            match &over.exact {
                Some(Geo::Trimmed { loops, .. }) => loops.iter().flatten().cloned().collect(),
                Some(g @ Geo::Surface { .. }) => Srf::of(g).map(|s| [(0, 0.0), (0, 1.0), (1, 0.0), (1, 1.0)].iter().map(|&(d, at)| s.isocurve(d, at)).collect()).unwrap_or_default(),
                _ => Vec::new(),
            }
        } else {
            over.sub.iter().filter(|p| p.edge.is_some()).filter_map(|p| p.exact.clone()).collect()
        };
        let n = curves.len() + edges.len();
        if n == 0 { return Err(format!("{LABEL}: select curves or edges on the Flow surface (Border=Yes takes all its edges)")); }
        let mut r = Reply::finish(Vec::new()).say(format!("{LABEL}: {n} curves on the Base"));
        r.smart_flow = Some(om9_addon_abi::session::SmartFlowOp::Pull { dest, curves, edges });
        Ok(r)
    });
    if !r.done && r.want == Want::Nothing {
        r = r.want(Want::Objects).pick(&["curve"]);
    }
    r
}
