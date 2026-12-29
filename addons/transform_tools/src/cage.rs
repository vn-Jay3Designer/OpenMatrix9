// SPDX-License-Identifier: LGPL-2.1-or-later
//! Cage, Cage Edit and Release From Cage with the steps of Matrix and Rhino 5: a line, a
//! rectangle or a box of control points shapes the objects it holds. Its points can be moved in
//! the command, and later with Points On or the manipulator: the objects follow.
use super::*;
use serde::{Deserialize, Serialize};
use om9_addon_abi::session::{CAGE_EDIT_KEY, CageOp, OptionToken, Plane};
use om9_addon_geom::cage::Cage;

fn cage_of(s: &Selected) -> Option<Cage> {
    let cage: Cage = serde_json::from_value(s.gem.as_ref()?.get(CAGE_EDIT_KEY)?.clone()).ok()?;
    match &s.exact {
        Some(Geo::Nurbs { points, .. } | Geo::Polyline { points, .. }) => cage.read(points).or(Some(cage)),
        Some(Geo::Line { start, end }) => cage.read(&[*start, *end]).or(Some(cage)),
        _ => Some(cage),
    }
}

const PARAMS: [&str; 6] = ["XPointCount", "YPointCount", "ZPointCount", "XDegree", "YDegree", "ZDegree"];

fn with_params(flow: Flow) -> Flow {
    PARAMS.iter().enumerate().fold(flow, |f, (i, n)| f.num(n, if i < 3 { 4.0 } else { 3.0 }))
}

fn params(c: &Collected, flow: &Flow, live: [bool; 3]) -> Result<([usize; 3], [usize; 3]), String> {
    let mut count = [1; 3];
    let mut degree = [1; 3];
    for i in 0..3 {
        if !live[i] { continue; }
        let (n, d) = (c.num(flow, PARAMS[i]).round(), c.num(flow, PARAMS[i + 3]).round());
        if !(2.0..=20.0).contains(&n) { return Err(format!("{} must be from 2 to 20", PARAMS[i])); }
        if !(1.0..=11.0).contains(&d) { return Err(format!("{} must be from 1 to 11", PARAMS[i + 3])); }
        // Fewer points than the degree needs: the degree gives way, as in Rhino.
        (count[i], degree[i]) = (n as usize, (d as usize).min(n as usize - 1));
    }
    Ok((count, degree))
}

/// The box round the objects along the axes of `plane`; no points across a direction the
/// objects have no size in.
fn around(objects: &[&Selected], plane: &Plane) -> (Vec3, [Vec3; 3], [bool; 3]) {
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    let mut take = |p: Vec3| {
        let l = plane.local(p);
        for i in 0..3 { lo[i] = lo[i].min(l[i]); hi[i] = hi[i].max(l[i]); }
    };
    for s in objects {
        match &s.mesh {
            Some(m) if !m.vertices.is_empty() => m.vertices.iter().for_each(|p| take(*p)),
            _ if !s.points.is_empty() => s.points.iter().for_each(|p| take(*p)),
            _ => for i in 0..8 { take([0, 1, 2].map(|a| s.bbox[i >> a & 1][a])); }
        }
    }
    frame_box(plane, lo, hi)
}

fn frame_box(plane: &Plane, lo: Vec3, hi: Vec3) -> (Vec3, [Vec3; 3], [bool; 3]) {
    let dirs = [plane.x, plane.y, plane.normal()];
    let big = (0..3).map(|i| hi[i] - lo[i]).fold(0.0, f64::max);
    let live: [bool; 3] = std::array::from_fn(|i| hi[i] - lo[i] > 1e-4 * big.max(1e-3));
    (plane.at(lo[0], lo[1], lo[2]), std::array::from_fn(|i| scale(dirs[i], if live[i] { hi[i] - lo[i] } else { 1.0 })), live)
}

fn drawn_box(e: &Event, c: &Collected, hover: Option<Vec3>, flat: bool) -> Option<(Vec3, [Vec3; 3], [bool; 3])> {
    let (a, b) = (e.plane.local(c.p(0)?), e.plane.local(c.p(1).or(hover)?));
    let height = if flat || c.p(1).is_none() { 0.0 } else {
        c.n(0).or_else(|| c.p(2).or(hover).map(|p| e.plane.local(p)[2] - a[2])).unwrap_or(0.0)
    };
    let (lo, hi) = ([a[0].min(b[0]), a[1].min(b[1]), a[2].min(a[2] + height)], [a[0].max(b[0]), a[1].max(b[1]), a[2].max(a[2] + height)]);
    let made = frame_box(&e.plane, lo, hi);
    (made.2.iter().filter(|x| **x).count() >= 2).then_some(made)
}

/// A cage on its own, for Cage Edit: drawn as a box, or round the objects selected before.
pub fn create(e: &Event) -> Reply {
    const LABEL: &str = "Create Cage";
    let started: Collected = om9_addon_geom::cmd::load(e);
    let round = match started.options.get("_round") {
        Some(v) => v == "Yes",
        None => !e.selection.is_empty(),
    };
    let flow = if round {
        with_params(Flow::new(LABEL).plain()).confirm("Press Enter for a cage around the selected objects")
    } else {
        with_params(Flow::new(LABEL).no_selection().plain())
            .point("First corner of cage base").point("Other corner of cage base").value("Height", 5.0)
    };
    let build = |c: &Collected, h: Option<Vec3>| -> Result<Cage, String> {
        let (o, axes, live) = if round { around(&c.objects(e), &e.plane) } else { drawn_box(e, c, h, false).ok_or("the cage has no size")? };
        let (count, degree) = params(c, &flow, live)?;
        Ok(Cage::new(o, axes, count, degree, None))
    };
    let mut r = flow.step(e, &|c, h| Show { geo: build(c, h).map(|c| vec![c.wire()]).unwrap_or_default(), ..Default::default() }, &|c| {
        let cage = build(c, None).map_err(|w| format!("{LABEL}: {w}"))?;
        let mut r = Reply::finish(vec![cage.wire()]).say(format!("{LABEL}: {} points. Run Cage Edit to tie objects to it", cage.now.len()));
        r.cage = Some(CageOp::Keep { id: None, record: serde_json::to_value(&cage).unwrap_or_default() });
        Ok(r)
    });
    if !r.done { r.state["options"]["_round"] = if round { "Yes" } else { "No" }.into(); }
    r
}

/// Moving the points of a cage inside the command.
#[derive(Default, Serialize, Deserialize)]
struct Shaping {
    /// Without the objects it holds: those are in the cage's record and in `ids`.
    cage: Option<Cage>,
    cage_id: Option<String>,
    ids: Vec<String>,
    pick: String,
    picked: Vec<usize>,
    #[serde(default)]
    undo: Vec<Vec<Vec3>>,
}

const PICKS: [&str; 7] = ["Point", "XRow", "YRow", "ZRow", "XYLayer", "XZLayer", "YZLayer"];

/// The points picked together with point `k`.
fn group(cage: &Cage, pick: &str, k: usize) -> Vec<usize> {
    let at = cage.place(k);
    // The directions along which the pick runs.
    let run: [bool; 3] = match pick {
        "XRow" => [true, false, false],
        "YRow" => [false, true, false],
        "ZRow" => [false, false, true],
        "XYLayer" => [true, true, false],
        "XZLayer" => [true, false, true],
        "YZLayer" => [false, true, true],
        _ => [false; 3],
    };
    let mut all: Vec<usize> = (0..cage.now.len()).filter(|&j| { let q = cage.place(j); (0..3).all(|i| run[i] || q[i] == at[i]) }).collect();
    all.sort_by_key(|&j| j != k);
    all
}

/// The cage with everything it holds: what it held before, and the objects newly tied to it.
fn full(e: &Event, st: &Shaping) -> Cage {
    let mut cage = st.cage.clone().unwrap_or_else(|| Cage::new([0.0; 3], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [2; 3], [1; 3], None));
    let find = |id: &str| e.selection.iter().find(|s| s.id == id);
    if let Some(old) = st.cage_id.as_deref().and_then(find).and_then(cage_of) {
        // An object changed another way since is taken as it is now, if it is selected again.
        cage.captives = old.captives.into_iter().filter(|c| find(&c.id).is_none_or(|s| Cage::holds(c, s))).collect();
    }
    let new: Vec<&Selected> = st.ids.iter().filter(|id| !cage.captives.iter().any(|c| c.id == **id)).filter_map(|id| find(id)).collect();
    cage.capture(new);
    cage
}

fn shaping(e: &Event, mut st: Shaping, start: bool) -> Reply {
    const LABEL: &str = "Cage Edit";
    let mut error = None;
    let Some(mut cage) = st.cage.take() else { return Reply::finish(Vec::new()) };
    let mut hover = None;
    let up = e.plane.normal();
    if !start {
        match &e.input {
            Input::Point { point } if st.picked.is_empty() => {
                if let Some(k) = cage.closest(*point, e.view_ray(), up) { st.picked = group(&cage, &st.pick, k); }
            }
            Input::Point { point } => {
                let d = sub(*point, cage.now[st.picked[0]]);
                // A click moves in the CPlane; a point given exactly is the place itself.
                let d = if e.view_ray().is_some() { sub(d, scale(up, dot(d, up))) } else { d };
                move_picked(&mut cage, &mut st, d);
            }
            Input::Hover { point } => hover = Some(*point),
            Input::Text { text } => {
                let last = st.picked.first().map(|&k| cage.now[k]);
                match (om9_addon_abi::session::parse_point(text, &e.plane, last), last) {
                    (Some(p), Some(at)) => move_picked(&mut cage, &mut st, sub(p, at)),
                    (Some(p), None) => if let Some(k) = cage.now.iter().map(|q| dist(*q, p)).enumerate().min_by(|a, b| a.1.total_cmp(&b.1)) {
                        st.picked = group(&cage, &st.pick, k.0);
                    },
                    (None, _) => error = Some(format!("{text}: type a point (x,y,z or @dx,dy,dz)")),
                }
            }
            Input::Option { name, value } if name.eq_ignore_ascii_case("Pick") => {
                let at = PICKS.iter().position(|p| *p == st.pick).unwrap_or(0);
                let to = match value { Some(v) => PICKS.iter().position(|p| p.eq_ignore_ascii_case(v)), None => Some((at + 1) % PICKS.len()) };
                match to { Some(i) => { st.pick = PICKS[i].into(); st.picked.clear(); } None => error = Some(format!("Pick: one of {}", PICKS.join(", "))) }
            }
            Input::Undo => undo(&mut cage, &mut st),
            Input::Option { name, .. } if name.eq_ignore_ascii_case("Undo") => undo(&mut cage, &mut st),
            Input::Option { name, .. } => error = Some(format!("{name}: unknown option")),
            Input::Enter if !st.picked.is_empty() => st.picked.clear(),
            Input::Enter => {
                st.cage = Some(cage);
                return finish(LABEL, full(e, &st), st.cage_id);
            }
            _ => {}
        }
    }
    st.cage = Some(cage);
    let mut all = full(e, &st);
    if let (Some(h), Some(&k)) = (hover, st.picked.first()) {
        let d = sub(h, all.now[k]);
        let d = if e.view_ray().is_some() { sub(d, scale(up, dot(d, up))) } else { d };
        for &j in &st.picked { all.now[j] = add(all.now[j], d); }
    }
    let mut preview: Vec<Geo> = all.now.iter().map(|p| Geo::Point { point: *p }).collect();
    preview.push(all.wire());
    // What the objects look like now: solids by their faces' control points, quickly.
    for c in all.captives.iter().take(20) {
        let sel = match &c.before {
            Some(Geo::Mesh { vertices, triangles, .. }) => Selected { mesh: Some(om9_addon_abi::session::SelectedMesh { vertices: vertices.clone(), triangles: triangles.clone() }), ..Default::default() },
            Some(Geo::Brep { faces, .. }) => {
                for f in faces.iter().take(200) {
                    let f = if let Geo::Trimmed { loops, .. } = f { loops.iter().flatten().cloned().collect() } else { vec![f.clone()] };
                    preview.extend(f.into_iter().filter_map(|g| om9_addon_geom::cmd::deformed_preview(&Selected { exact: Some(g), ..Default::default() }, &|p| all.map(p))));
                }
                continue;
            }
            Some(g) => Selected { exact: Some(g.clone()), ..Default::default() },
            None => continue,
        };
        preview.extend(om9_addon_geom::cmd::deformed_preview(&sel, &|p| all.map(p)));
    }
    let prompt = if st.picked.is_empty() { "Select cage points to edit. Press Enter when done" } else { "Point to move to" };
    let mut options = vec![OptionToken::choice("Pick", &st.pick, &PICKS)];
    if !st.undo.is_empty() || !st.picked.is_empty() { options.push(OptionToken::action("Undo")); }
    let rubber = st.picked.first().map(|&k| st.cage.as_ref().unwrap().now[k]);
    let r = Reply::ask(prompt, json!({ "shaping": st })).with_options(options).want(Want::Point).preview(preview).rubber(rubber);
    match error { Some(w) => r.refuse(w), None => r }
}

fn move_picked(cage: &mut Cage, st: &mut Shaping, d: Vec3) {
    st.undo.push(cage.now.clone());
    if st.undo.len() > 20 { st.undo.remove(0); }
    for &k in &st.picked { cage.now[k] = add(cage.now[k], d); }
    st.picked.clear();
}

fn undo(cage: &mut Cage, st: &mut Shaping) {
    if !st.picked.is_empty() { st.picked.clear(); } else if let Some(now) = st.undo.pop() { cage.now = now; }
}

fn finish(label: &str, mut cage: Cage, id: Option<String>) -> Reply {
    let untouched = !cage.moved(&Cage::new(cage.origin, cage.axes, cage.count, cage.degree, None)) && id.is_none();
    let (bent, carried, refused) = if untouched { Default::default() } else { cage.shape() };
    let mut r = Reply::finish(Vec::new()).say(format!("{label}: {} objects follow the cage{}. Its points can still be moved (Points On)", cage.captives.len(),
        if refused.is_empty() { String::new() } else { format!(" ({} cannot be bent)", refused.len()) }));
    r.replace = bent.into_iter().map(|(id, geo)| Replacement { id, geo }).collect();
    if !carried.is_empty() {
        r.transform = Some(TransformOp { matrices: Vec::new(), keep_original: false,
            per_object: carried.into_iter().map(|(id, matrix)| ObjectMatrix { id, matrix }).collect() });
    }
    match &id {
        Some(id) => r.replace.push(Replacement { id: id.clone(), geo: cage.wire() }),
        None => r.create.push(cage.wire()),
    }
    r.cage = Some(CageOp::Keep { id, record: serde_json::to_value(&cage).unwrap_or_default() });
    r
}

pub fn edit(e: &Event) -> Reply {
    const LABEL: &str = "Cage Edit";
    if let Some(st) = e.state.get("shaping").and_then(|v| serde_json::from_value::<Shaping>(v.clone()).ok()) {
        return shaping(e, st, false);
    }
    // A cage among the selected objects is the control object.
    let ready = |e: &Event| -> Option<Reply> {
        let (s, cage) = e.selection.iter().find_map(|s| Some((s, cage_of(s)?)))?;
        let ids: Vec<String> = e.selection.iter().filter(|o| o.id != s.id).map(|o| o.id.clone()).collect();
        if ids.is_empty() && cage.captives.is_empty() { return None; }
        let bare = Cage { captives: Vec::new(), ..cage };
        Some(shaping(e, Shaping { cage: Some(bare), cage_id: Some(s.id.clone()), ids, pick: "Point".into(), ..Default::default() }, true))
    };
    if matches!(e.input, Input::Start | Input::Enter)
        && !e.state.get("selected").and_then(serde_json::Value::as_bool).unwrap_or(false)
        && let Some(r) = ready(e) { return r; }
    let mut started: Collected = om9_addon_geom::cmd::load(e);
    if let Input::Option { name, value: Some(v) } = &e.input && ["ControlObject", "CoordinateSystem"].iter().any(|n| n.eq_ignore_ascii_case(name)) {
        started.options.insert(if name.eq_ignore_ascii_case("ControlObject") { "ControlObject" } else { "CoordinateSystem" }.into(), v.clone());
    }
    let chosen = |c: &Collected, name: &str, all: &[&'static str]| -> &'static str {
        all.iter().find(|x| c.options.get(name).is_some_and(|v| v.eq_ignore_ascii_case(x))).copied().unwrap_or(all[0])
    };
    const CONTROLS: [&str; 5] = ["BoundingBox", "Line", "Rectangle", "Box", "Cage"];
    const SYSTEMS: [&str; 3] = ["World", "CPlane", "3Point"];
    // A click on the option steps to the next one: the steps must be those of the new value.
    let step_to = |now: &'static str, all: &[&'static str], name: &str| match &e.input {
        Input::Option { name: n, value: None } if n.eq_ignore_ascii_case(name) => all[(all.iter().position(|x| *x == now).unwrap_or(0) + 1) % all.len()],
        _ => now,
    };
    let control = step_to(chosen(&started, "ControlObject", &CONTROLS), &CONTROLS, "ControlObject");
    let system = step_to(chosen(&started, "CoordinateSystem", &SYSTEMS), &SYSTEMS, "CoordinateSystem");
    let mut flow = Flow::new(LABEL).objects_first("Select captive objects").plain().choice("ControlObject", &CONTROLS, "BoundingBox");
    if control == "BoundingBox" { flow = flow.choice("CoordinateSystem", &SYSTEMS, "World"); }
    if control != "Cage" { flow = with_params(flow); }
    flow = flow.choice("Region", &["Global", "Local"], "Global").num("Falloff", 5.0);
    flow = match (control, system) {
        ("Line", _) => flow.point("Start of line").point("End of line"),
        ("Rectangle", _) => flow.point("First corner of rectangle").point("Other corner of rectangle"),
        ("Box", _) => flow.point("First corner of base").point("Other corner of base").value("Height", 5.0),
        ("Cage", _) => flow.object("Select the cage"),
        (_, "3Point") => flow.point("Origin of the coordinate system").point("Point on X axis").point("Point on the XY plane"),
        _ => flow.confirm("Control object: Enter for the bounding box, or choose ControlObject"),
    };
    let build = |c: &Collected, h: Option<Vec3>| -> Result<Cage, String> {
        let (o, axes, live) = match control {
            "Line" => {
                let (a, b) = c.p(0).zip(c.p(1).or(h)).ok_or("the line")?;
                let x = sub(b, a);
                if norm(x) < 1e-6 { return Err("the line has no length".into()); }
                let f = Frame::new(a, if norm(cross(x, e.plane.normal())) > 1e-9 { cross(cross(x, e.plane.normal()), x) } else { e.plane.x }, x);
                (a, [x, unit(f.y), unit(f.z)], [true, false, false])
            }
            "Rectangle" | "Box" => drawn_box(e, c, h, control == "Rectangle").ok_or("the control object has no size")?,
            _ => {
                let plane = match system {
                    "World" => Plane::default(),
                    "CPlane" => e.plane.clone(),
                    _ => {
                        let f = c.p(0).zip(c.p(1)).zip(c.p(2)).and_then(|((a, b), p)| three_point_frame(a, b, p)).ok_or("the three points must not lie on one line")?;
                        Plane { origin: f.origin, x: f.x, y: f.y }
                    }
                };
                around(&c.objects(e), &plane)
            }
        };
        let (count, degree) = params(c, &flow, live)?;
        let falloff = if c.opt(&flow, "Region") == "Local" {
            let f = c.num(&flow, "Falloff");
            if !(f > 1e-6) { return Err("Falloff must be more than 0".into()); }
            Some(f)
        } else { None };
        Ok(Cage::new(o, axes, count, degree, falloff))
    };
    flow.step(e, &|c, h| Show { geo: if c.selected && control != "Cage" { build(c, h).map(|c| vec![c.wire()]).unwrap_or_default() } else { Vec::new() }, ..Default::default() }, &|c| {
        let (cage, cage_id) = if control == "Cage" {
            let (s, _) = c.surface(e, 0).ok_or("Cage Edit: select the cage")?;
            let mut cage = cage_of(s).ok_or("Cage Edit: that is not a cage (make one with Create Cage)")?;
            cage.captives.clear();
            if c.opt(&flow, "Region") == "Local" { cage.falloff = Some(c.num(&flow, "Falloff").max(1e-6)); }
            (cage, Some(s.id.clone()))
        } else {
            (build(c, None).map_err(|w| format!("{LABEL}: {w}"))?, None)
        };
        Ok(shaping(e, Shaping { cage: Some(cage), cage_id, ids: c.objects.clone(), pick: "Point".into(), ..Default::default() }, true))
    })
}

/// The objects keep the shape they have and no longer follow the cage.
pub fn release(e: &Event) -> Reply {
    const LABEL: &str = "Release From Cage";
    let flow = Flow::new(LABEL).objects_first("Select objects to release, or a cage to release all it holds");
    flow.step(e, &|_, _| Show::default(), &|c| {
        let ids: Vec<String> = c.objects(e).iter().map(|s| s.id.clone()).collect();
        let mut r = Reply::finish(Vec::new()).say(format!("{LABEL}: done"));
        r.cage = Some(CageOp::Release { ids });
        Ok(r)
    })
}
