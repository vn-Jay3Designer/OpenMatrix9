// SPDX-License-Identifier: LGPL-2.1-or-later
//! Emboss and Matrix Art: reliefs from closed curves, one operation upon another
//! ([`om9_addon_geom::relief`]). Emboss takes its operations one after another; Matrix Art makes
//! one operation of the curves on each layer, the lowest layer first.
use om9_addon_abi::session::*;
use om9_addon_geom::cmd::{load, save};
use om9_addon_geom::eval_geo;
use om9_addon_geom::relief::{Back, Given, JOINS, Join, MAX_CELLS, Op, PROFILES, Picture, Plan, Profile, Smooth, band, build, geometry, heightfield, nearness, revolved, surface};
use serde::{Deserialize, Serialize};

pub const EMBOSS: &str = "EmbossClayEmboss";
pub const MATRIX_ART: &str = "EmbossMatrixArt";

const TYPES: [&str; 6] = ["Core", "Mesh", "Thickness", "Symmetry", "Surface", "Image"];
/// Where the rectangle of the relief stands about the origin of the plane.
const POSITIONS: [&str; 5] = ["Center", "BottomLeft", "BottomRight", "TopLeft", "TopRight"];
/// The operations: what each needs is asked for when it is added.
const KINDS: [&str; 10] = ["ByProfile", "Extrude", "Geometry", "Revolve", "Texture", "Stamp", "CarbonCopy", "CarbonCopyByBrush", "Brush", "Smooth"];
/// Host setting: the folder of the Emboss resources (`profiles`, `textures`, `stamps`).
pub const RESOURCES: &str = "_om9_emboss_resources";
type P2 = [f64; 2];
/// How a higher layer meets the lower ones in Matrix Art.
const RELATIONS: [&str; 6] = ["Build", "Cut", "Grid", "Trim/Build", "Trim/Cut", "Trim/Grid"];

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Operation {
    name: String,
    /// Closed curves in the plane of the relief.
    loops: Vec<Vec<[f64; 2]>>,
    profile: String,
    height: f64,
    start: f64,
    width: f64,
    join: String,
    #[serde(default)]
    image: String,
    tiles: f64,
    #[serde(default)]
    kind: String,
    /// Open curves of ByProfile and Extrude, the curve of Revolve, or brush strokes.
    #[serde(default)]
    lines: Vec<Vec<P2>>,
    /// The object of Geometry: vertices over the plane, and triangles.
    #[serde(default)]
    object: Option<(Vec<Vec3>, Vec<[u32; 3]>)>,
    #[serde(default)]
    down: bool,
    #[serde(default)]
    rotation: f64,
    /// Heights of a drawn profile, from the curve to the middle.
    #[serde(default)]
    drawn: Vec<f64>,
    #[serde(default)]
    smooth_after: bool,
    #[serde(default)]
    fill_inside: bool,
}

impl Operation {
    fn brushes(&self) -> bool { matches!(self.kind.as_str(), "Brush" | "Smooth" | "CarbonCopyByBrush") }
}

fn ease(t: f64) -> f64 { let t = t.clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }

fn frame(points: impl Iterator<Item = P2>) -> Option<(P2, P2)> {
    points.fold(None, |all: Option<(P2, P2)>, p| {
        let (lo, hi) = all.unwrap_or((p, p));
        Some(([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])]))
    })
}

/// Only the outer curves: a curve inside another no longer makes a hole.
fn outer(loops: &[Vec<P2>]) -> Vec<Vec<P2>> {
    let within = |p: P2, l: &[P2]| (0..l.len()).filter(|i| {
        let (a, b) = (l[*i], l[(i + 1) % l.len()]);
        (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
    }).count() % 2 == 1;
    loops.iter().enumerate().filter(|(i, l)| !loops.iter().enumerate().any(|(j, other)| *i != j && within(l[0], other))).map(|(_, l)| l.clone()).collect()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Project {
    ops: Vec<Operation>,
    active: usize,
    /// The curves of the next operation are being picked.
    picking: bool,
    /// The path of a picture is being typed.
    asking: bool,
    kind: String,
    cap: f64,
    delete_base: bool,
    size: [f64; 2],
    cells: usize,
    /// Curves already in an operation.
    used: Vec<String>,
    plane: Option<Plane>,
    /// The kind asked for when an operation is added; empty: from what is selected.
    #[serde(default)]
    adding: String,
    /// The points of a brush stroke are being clicked for the active operation.
    #[serde(default)]
    drawing: bool,
    /// The curve of a drawn profile is being picked for the active operation.
    #[serde(default)]
    profiling: bool,
    #[serde(default)]
    position: String,
    /// A name is being typed for this option: ImageFile, SaveProfile or SaveProject.
    #[serde(default)]
    naming: String,
    /// Where Type=Image writes its picture.
    #[serde(default)]
    file: String,
    #[serde(default)]
    resources: String,
}

impl Project {
    /// The rectangle of the relief.
    fn rectangle(&self) -> (P2, P2) {
        let [w, h] = self.size;
        let lo = match self.position.as_str() {
            "BottomLeft" => [0.0, 0.0],
            "BottomRight" => [-w, 0.0],
            "TopLeft" => [0.0, -h],
            "TopRight" => [-w, -h],
            _ => [-w / 2.0, -h / 2.0],
        };
        (lo, [lo[0] + w, lo[1] + h])
    }

    fn picture(&self, op: &Operation) -> Result<Picture, String> {
        let image = om9_tools::read_image(&picture_file(&self.resources, &op.image))?;
        let mut picture = Picture::new([image.w, image.h], image.px, op.tiles).ok_or("the picture is empty")?;
        picture.turn = op.rotation.to_radians();
        Ok(picture)
    }

    fn kept_profile(&self, name: &str) -> Option<Vec<f64>> {
        let path = std::path::Path::new(&self.resources).join("profiles").join(format!("{name}.json"));
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok().filter(|v: &Vec<f64>| v.len() > 1 && v.iter().all(|x| x.is_finite()))
    }

    fn profiles(&self, op: &Operation) -> Vec<String> {
        let mut all: Vec<String> = PROFILES.iter().map(|p| (*p).to_owned()).collect();
        if !op.drawn.is_empty() { all.push("Drawn".into()); }
        all.extend(kept(&self.resources, "profiles"));
        all
    }

    fn plan(&self, art: bool, coarse: bool) -> Result<Plan, String> {
        let base = (!self.delete_base && !art).then(|| self.rectangle());
        let mut ops: Vec<Op> = Vec::with_capacity(self.ops.len());
        let detail = if coarse { 120 } else { 400 };
        for op in &self.ops {
            let (join, trim) = if art {
                let (trim, relation) = op.join.strip_prefix("Trim/").map_or((false, op.join.as_str()), |r| (true, r));
                (match relation { "Cut" => Join::Absolute, "Grid" => Join::Highest, _ => Join::Add }, trim)
            } else {
                (Join::named(&op.join), false)
            };
            let whole = || base.or_else(|| frame(ops.iter().flat_map(|o| o.loops.iter().flatten().copied()))).unwrap_or_else(|| self.rectangle());
            let rectangle = |(lo, hi): (P2, P2)| vec![vec![lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]]];
            let profile = match op.profile.as_str() {
                "Drawn" => Profile::Drawn(op.drawn.clone()),
                name if PROFILES.contains(&name) => Profile::named(name),
                name => Profile::Drawn(self.kept_profile(name).ok_or(format!("the profile {name} is no longer in the library"))?),
            };
            let mut made = Op {
                loops: if op.fill_inside { outer(&op.loops) } else { op.loops.clone() },
                profile,
                height: op.height,
                start: op.start,
                width: (op.width > 0.0).then_some(op.width),
                join,
                trim,
                picture: None,
                given: None,
                smooth: None,
            };
            let radius = if op.width > 0.0 { op.width / 2.0 } else { 1.0 };
            match op.kind.as_str() {
                "Geometry" => {
                    let (vertices, triangles) = op.object.as_ref().ok_or("choose an object for this operation")?;
                    let (loops, given) = geometry(vertices, triangles, !op.down, detail).ok_or("the object has no size seen from above")?;
                    if made.loops.is_empty() { made.loops = loops; }
                    made.given = Some(given);
                }
                "Revolve" => {
                    let mut found = op.lines.iter().filter_map(|l| revolved(l));
                    let (loops, given) = found.next().ok_or("Revolve needs an open curve whose ends are apart")?;
                    made.loops = loops;
                    made.given = Some(given);
                    // Several curves: each its own operation, joined alike.
                    let more: Vec<Op> = found.map(|(loops, given)| Op { loops, given: Some(given), ..made.clone() }).collect();
                    ops.push(made);
                    ops.extend(more);
                    if op.smooth_after { self.soften(op, &mut ops); }
                    continue;
                }
                "Brush" | "CarbonCopyByBrush" | "Smooth" => {
                    let strokes: Vec<Vec<P2>> = op.lines.iter().filter(|l| !l.is_empty()).cloned().collect();
                    let near = (!strokes.is_empty()).then(|| nearness(strokes.clone(), radius));
                    if op.kind == "Smooth" {
                        if ops.is_empty() { return Err("Smooth evens out the operations before it: put it after one".into()); }
                        let weight = near.map(|n| Given(std::sync::Arc::new(move |p| ease(n.0(p)))));
                        if weight.is_some() && made.loops.is_empty() {
                            made.loops = band(strokes, radius).map(|b| b.0).unwrap_or_default();
                        }
                        made.smooth = Some(Smooth { radius: op.height.abs(), weight });
                    } else {
                        // Nothing brushed yet: the operation waits without changing anything.
                        let Some(near) = near else { continue };
                        let over = whole();
                        let picture = if op.kind == "Brush" { None } else if op.image.is_empty() { continue } else { Some(self.picture(op)?.over(over.0, over.1)) };
                        if made.loops.is_empty() { made.loops = band(strokes, radius).map(|b| b.0).unwrap_or_default(); }
                        made.trim = base.is_some() || !ops.is_empty();
                        made.given = Some(Given(std::sync::Arc::new(move |p| ease(near.0(p)) * picture.as_ref().map_or(1.0, |i| i.at(p)))));
                    }
                }
                "CarbonCopy" | "Texture" | "Stamp" => {
                    if made.loops.is_empty() { made.loops = rectangle(whole()); }
                    if op.image.is_empty() {
                        if op.kind == "CarbonCopy" && ops.is_empty() && base.is_none() && self.ops.len() > 1 { continue; }
                    } else {
                        made.picture = Some(self.picture(op)?);
                    }
                }
                _ => {
                    if !op.image.is_empty() { made.picture = Some(self.picture(op)?); }
                    // Along open curves: a band whose middle line has the full height.
                    if !op.lines.is_empty() {
                        let (loops, near) = band(op.lines.clone(), radius).ok_or("the curve has no length")?;
                        let mut along = made.clone();
                        let profile = std::mem::replace(&mut along.profile, Profile::Flat);
                        along.loops = loops;
                        along.given = Some(Given(std::sync::Arc::new(move |p| profile.rise(near.0(p)))));
                        if !made.loops.is_empty() { ops.push(made); }
                        made = along;
                    }
                }
            }
            ops.push(made);
            if op.smooth_after { self.soften(op, &mut ops); }
        }
        let back = match self.kind.as_str() {
            "Mesh" | "Surface" | "Image" => Back::Open,
            "Thickness" => Back::Thickness(self.cap),
            "Symmetry" => Back::Symmetry(self.cap),
            _ => Back::Core(self.cap),
        };
        Ok(Plan { ops, base, cells: if coarse { self.cells.min(90) } else { self.cells }, back })
    }

    /// AutoSmooth: the operation just made is evened out inside its own outline.
    fn soften(&self, op: &Operation, ops: &mut Vec<Op>) {
        let Some(made) = ops.last() else { return };
        let Some((lo, hi)) = frame(made.loops.iter().flatten().copied()) else { return };
        let radius = (op.height.abs() / 3.0).clamp(0.05, (hi[0] - lo[0]).max(hi[1] - lo[1]) / 10.0);
        let soft = Op { smooth: Some(Smooth { radius, weight: None }), given: None, picture: None, ..made.clone() };
        ops.push(soft);
    }

    fn mesh(&self, art: bool, coarse: bool) -> Result<Geo, String> {
        let mesh = build(&self.plan(art, coarse)?)?;
        let plane = self.plane.unwrap_or_default();
        if self.kind == "Surface" && !coarse {
            let Some(Geo::Surface { degree, size, points, weights, knots }) = surface(&mesh, self.cells) else { return Err("the relief is too small for a surface".into()) };
            let points = points.iter().map(|p| plane.at(p[0], p[1], p[2])).collect();
            return Ok(Geo::Surface { degree, size, points, weights, knots });
        }
        let vertices = mesh.vertices.iter().map(|p| plane.at(p[0], p[1], p[2])).collect();
        let mesh = om9_addon_geom::mesh::Mesh { vertices, triangles: mesh.triangles };
        Ok(mesh.geo(if art { "Matrix Art" } else { "Emboss" }, None, None))
    }
}

/// A closed curve on the plane, its corners among the points; or why it can't be used.
fn outline(s: &Selected, plane: &Plane) -> Result<Vec<[f64; 2]>, String> {
    match trace(s, plane)? {
        (points, true) => Ok(points),
        _ => Err(format!("{} is not closed", if s.name.is_empty() { "the curve" } else { &s.name })),
    }
}

/// A flat curve on the plane and whether it is closed.
fn trace(s: &Selected, plane: &Plane) -> Result<(Vec<P2>, bool), String> {
    let name = if s.name.is_empty() { "the curve" } else { &s.name };
    let points: Vec<Vec3> = match &s.exact {
        Some(Geo::Polyline { points, .. }) => points.clone(),
        Some(g @ Geo::Nurbs { degree, knots, points, .. }) => {
            let (a, b) = (knots[*degree], knots[points.len()]);
            let mut spans: Vec<f64> = knots[*degree..=points.len()].to_vec();
            spans.dedup_by(|x, y| (*x - *y).abs() < (b - a) * 1e-9);
            let each = if *degree == 1 { 1 } else { (400 / spans.len().max(1)).clamp(6, 48) };
            spans
                .windows(2)
                .flat_map(|w| (0..each).map(move |i| w[0] + (w[1] - w[0]) * i as f64 / each as f64))
                .filter_map(|u| eval_geo(g, (u - a) / (b - a)))
                .chain(eval_geo(g, 1.0))
                .collect()
        }
        Some(g @ (Geo::Circle { .. } | Geo::Arc { .. })) => om9_addon_geom::nurbs::samples(g, 256),
        _ => s.points.clone(),
    };
    let mut local: Vec<Vec3> = points.iter().map(|p| plane.local(*p)).collect();
    let size = local.iter().flat_map(|p| [p[0].abs(), p[1].abs()]).fold(1.0, f64::max);
    let mut closed = s.closed;
    if local.len() > 2 && dist(local[0], local[local.len() - 1]) <= size * 1e-6 {
        local.pop();
        closed = true;
    }
    if local.len() < if closed { 3 } else { 2 } {
        return Err(format!("{name} is not a closed shape"));
    }
    let (lo, hi) = local.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[2]), hi.max(p[2])));
    if hi - lo > size * 1e-3 {
        return Err(format!("{name} is not flat on the construction plane"));
    }
    Ok((local.iter().map(|p| [p[0], p[1]]).collect(), closed))
}

fn operation(name: String, loops: Vec<Vec<[f64; 2]>>, art: bool) -> Operation {
    Operation {
        name,
        loops,
        profile: "Round".into(),
        height: 1.0,
        start: 0.0,
        width: 0.0,
        join: if art { "Build" } else { "Add" }.into(),
        image: String::new(),
        tiles: 1.0,
        kind: "ByProfile".into(),
        lines: Vec::new(),
        object: None,
        down: false,
        rotation: 0.0,
        drawn: Vec::new(),
        smooth_after: false,
        fill_inside: false,
    }
}

/// What the picking step asks for.
fn wanted(p: &Project) -> String {
    let n = p.ops.len() + 1;
    match p.adding.as_str() {
        "Geometry" => format!("Emboss: select the surface, solid or mesh of operation {n}. Press Enter when done"),
        "Revolve" => format!("Emboss: select the open curves to revolve in operation {n}. Press Enter when done"),
        "CarbonCopy" => format!("Emboss: press Enter to lay the picture over the whole relief, or select closed curves for operation {n}"),
        "Brush" | "Smooth" | "CarbonCopyByBrush" => format!("Emboss: select open curves to brush along or closed curves to stay inside, or press Enter for operation {n}"),
        _ => format!("Emboss: select the curves of operation {n}. Press Enter when done"),
    }
}

/// The operation the selection makes.
fn chosen(e: &Event, p: &mut Project) -> Result<Operation, String> {
    let plane = p.plane.unwrap_or(e.plane);
    let fresh: Vec<&Selected> = e.selection.iter().filter(|s| !p.used.contains(&s.id)).collect();
    let curves: Vec<&Selected> = fresh.iter().copied().filter(|s| s.kind == "curve").collect();
    let objects: Vec<&Selected> = fresh.iter().copied().filter(|s| s.kind != "curve" && s.mesh.as_ref().is_some_and(|m| !m.triangles.is_empty())).collect();
    let kind = match p.adding.as_str() {
        "" if curves.is_empty() && !objects.is_empty() => "Geometry",
        "" => "ByProfile",
        kind => kind,
    }.to_owned();
    let mut op = operation((p.ops.len() + 1).to_string(), Vec::new(), false);
    op.kind = kind.clone();
    if kind == "Geometry" {
        if objects.is_empty() { return Err("select a surface, a solid or a mesh".into()); }
        let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
        for m in objects.iter().filter_map(|s| s.mesh.as_ref()) {
            let at = vertices.len() as u32;
            vertices.extend(m.vertices.iter().map(|v| plane.local(*v)));
            triangles.extend(m.triangles.iter().map(|t| t.map(|i| i + at)));
        }
        op.object = Some((vertices, triangles));
    }
    for s in &curves {
        let (points, closed) = trace(s, &plane)?;
        if closed && kind != "Revolve" { op.loops.push(points) } else if closed {
            return Err(format!("{} is closed: Revolve needs an open curve", if s.name.is_empty() { "the curve" } else { &s.name }));
        } else { op.lines.push(points) }
    }
    if matches!(kind.as_str(), "Texture" | "Stamp") && !op.lines.is_empty() { return Err("a picture needs closed curves".into()); }
    let free = op.brushes() || matches!(kind.as_str(), "CarbonCopy" | "Geometry");
    if op.loops.is_empty() && op.lines.is_empty() && !free { return Err("select the curves of the operation".into()); }
    match kind.as_str() {
        "Extrude" | "Texture" | "Stamp" | "CarbonCopy" => op.profile = "Flat".into(),
        "Brush" | "CarbonCopyByBrush" => (op.height, op.width) = (0.5, 2.0),
        "Smooth" => (op.height, op.width) = (0.5, 4.0),
        _ if !op.lines.is_empty() => op.width = 2.0,
        _ => {}
    }
    p.used.extend(curves.iter().chain(&objects).map(|s| s.id.clone()));
    p.plane = Some(plane);
    Ok(op)
}

/// An open curve as a profile: its first end stands on the curve of the operation, its last in
/// the middle.
fn drawn_profile(points: &[P2]) -> Result<Vec<f64>, String> {
    let (a, b) = (points[0], points[points.len() - 1]);
    let mut lo = points.iter().map(|p| p[0]).fold(f64::MAX, f64::min);
    let mut hi = points.iter().map(|p| p[0]).fold(f64::MIN, f64::max);
    if hi - lo < 1e-6 { return Err("the profile curve has no width".into()); }
    let back = b[0] < a[0];
    if back { std::mem::swap(&mut lo, &mut hi); }
    let floor = points.iter().map(|p| p[1]).fold(f64::MAX, f64::min);
    let top = points.iter().map(|p| p[1]).fold(f64::MIN, f64::max) - floor;
    if top < 1e-6 { return Err("the profile curve has no height".into()); }
    Ok((0..=128).map(|i| {
        let x = lo + (hi - lo) * i as f64 / 128.0;
        points.windows(2).filter_map(|w| {
            let (l, h) = (w[0][0].min(w[1][0]), w[0][0].max(w[1][0]));
            (x >= l - 1e-9 && x <= h + 1e-9).then(|| if h - l < 1e-9 { w[0][1].max(w[1][1]) } else { w[0][1] + (w[1][1] - w[0][1]) * ((x - w[0][0]) / (w[1][0] - w[0][0])).clamp(0.0, 1.0) })
        }).fold(f64::MIN, f64::max)
    }).map(|y| ((y - floor) / top).clamp(0.0, 1.0)).collect())
}

/// Write the relief as a heightfield picture: white is high.
fn write_picture(p: &Project) -> Result<String, String> {
    let mesh = build(&p.plan(false, false)?)?;
    let (size, light, [lo, hi]) = heightfield(&mesh, p.cells.max(64) * 2).ok_or("the relief is empty")?;
    let mut path = std::path::PathBuf::from(&p.file);
    if path.extension().is_none() { path.set_extension("tif"); }
    om9_tools::write_heightfield(&path, size, &light)?;
    Ok(format!("Emboss: {} written, {} × {} points, white is {} mm above black", path.display(), size[0], size[1], ((hi - lo) * 1e3).round() / 1e3))
}

/// The curves of the selection not used yet, as loops.
fn picked(e: &Event, project: &mut Project) -> Result<Vec<(String, Vec<[f64; 2]>)>, String> {
    let plane = project.plane.unwrap_or(e.plane);
    let curves: Vec<&Selected> =
        e.selection.iter().filter(|s| s.kind == "curve" && !project.used.contains(&s.id)).collect();
    if curves.is_empty() {
        return Err("select closed curves".into());
    }
    let mut out = Vec::with_capacity(curves.len());
    for s in curves {
        out.push((s.id.clone(), outline(s, &plane)?));
    }
    project.plane = Some(plane);
    project.used.extend(out.iter().map(|(id, _)| id.clone()));
    Ok(out)
}

/// One operation for the curves on each layer. The host gives every curve's layer and its place
/// among the layers in the settings.
fn by_layer(e: &Event, curves: Vec<(String, Vec<[f64; 2]>)>) -> Vec<Operation> {
    let layers = e.settings.get(HOST_LAYERS).cloned().unwrap_or_default();
    let mut found: std::collections::BTreeMap<(u64, String), Vec<Vec<[f64; 2]>>> = Default::default();
    for (id, path) in curves {
        let rank = layers[&id][0].as_u64().unwrap_or(0);
        let name = layers[&id][1].as_str().unwrap_or("Layer").to_owned();
        found.entry((rank, name)).or_default().push(path);
    }
    found.into_iter().map(|((_, name), loops)| operation(name, loops, true)).collect()
}

pub fn step(e: &Event) -> Reply {
    let art = e.command == MATRIX_ART;
    let title = if art { "Matrix Art" } else { "Emboss" };
    let mut p: Project = load(e);
    if matches!(e.input, Input::Start) || p.kind.is_empty() {
        p = Project {
            picking: true,
            kind: "Core".into(),
            cap: if art { 0.0 } else { 1.0 },
            delete_base: true,
            size: [30.0, 30.0],
            cells: 200,
            position: "Center".into(),
            ..Default::default()
        };
    }
    p.resources = e.settings.get(RESOURCES).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
    let mut error = None;
    if p.picking && let Input::Option { name, value } = &e.input && !art {
        if name.eq_ignore_ascii_case("OperationType") {
            let all: Vec<&str> = std::iter::once("Auto").chain(KINDS).collect();
            let now = if p.adding.is_empty() { "Auto" } else { p.adding.as_str() };
            let next = match value {
                Some(v) => all.iter().find(|k| k.eq_ignore_ascii_case(v)).copied(),
                None => all.iter().position(|k| *k == now).map(|i| all[(i + 1) % all.len()]),
            };
            match next {
                Some("Auto") => p.adding.clear(),
                Some(kind) => p.adding = kind.into(),
                None => error = Some(format!("OperationType is one of: {}", all.join(", "))),
            }
        } else if name.eq_ignore_ascii_case("LoadProject") {
            match value.as_deref().filter(|v| !v.is_empty()).ok_or("LoadProject=<name or file>".to_owned()).and_then(|v| load_project(&p.resources, v)) {
                Ok(kept) => { p = Project { resources: p.resources.clone(), ..kept }; return asked(p, art, title, None); }
                Err(why) => error = Some(why),
            }
        }
    }
    if p.picking {
        let take = matches!(e.input, Input::Enter) || (matches!(e.input, Input::Start) && !e.selection.is_empty());
        if take {
            if art {
                match picked(e, &mut p) {
                    Ok(curves) => {
                        p.ops = by_layer(e, curves);
                        p.active = p.ops.len() - 1;
                        p.picking = false;
                    }
                    Err(why) if matches!(e.input, Input::Enter) || !why.starts_with("select") => error = Some(format!("{title}: {why}")),
                    Err(_) => {}
                }
            } else {
                match chosen(e, &mut p) {
                    Ok(op) => {
                        p.drawing = op.brushes() && op.kind != "Smooth" && op.lines.is_empty();
                        p.asking = matches!(op.kind.as_str(), "Texture" | "Stamp" | "CarbonCopy" | "CarbonCopyByBrush");
                        p.ops.push(op);
                        p.active = p.ops.len() - 1;
                        p.picking = false;
                        p.adding.clear();
                    }
                    // Enter with nothing new goes back to the operations there are.
                    Err(why) if !p.ops.is_empty() && why.starts_with("select") => { p.picking = false; p.adding.clear(); }
                    Err(why) if matches!(e.input, Input::Enter) || !why.starts_with("select") => error = Some(format!("{title}: {why}")),
                    Err(_) => {}
                }
            }
        }
        if p.picking {
            let prompt = if art {
                "Matrix Art: select closed flat curves; each layer makes one level. Press Enter when done".to_owned()
            } else {
                wanted(&p)
            };
            let mut reply = Reply::ask(prompt, save(&p)).want(Want::Objects);
            if !art { reply = reply.with_options(adding_options(&p)); }
            return match error {
                Some(why) => reply.refuse(why),
                None => reply,
            };
        }
        return asked(p, art, title, None);
    }
    match &e.input {
        Input::Enter if p.asking => p.asking = false,
        Input::Enter if !p.naming.is_empty() => p.naming.clear(),
        Input::Enter if p.profiling => {
            let plane = p.plane.unwrap_or(e.plane);
            let curve = e.selection.iter().find(|s| s.kind == "curve" && !p.used.contains(&s.id));
            let made = curve.ok_or("select an open curve for the profile".to_owned()).and_then(|s| trace(s, &plane).or_else(|_| trace(s, &standing(s, &plane))))
                .and_then(|(points, closed)| if closed { Err("the profile curve must be open".into()) } else { drawn_profile(&points) });
            match made {
                Ok(drawn) => { let k = p.active; (p.ops[k].drawn, p.ops[k].profile) = (drawn, "Drawn".into()); p.profiling = false; }
                Err(why) => error = Some(format!("{title}: {why}")),
            }
        }
        Input::Enter if p.drawing => {
            let lines = &mut p.ops[p.active].lines;
            if lines.last().is_none_or(|l| l.is_empty()) { lines.pop(); p.drawing = false; } else { lines.push(Vec::new()); }
        }
        Input::Point { point } if p.drawing => {
            let at = p.plane.unwrap_or(e.plane).local(*point);
            let k = p.active;
            if p.ops[k].lines.is_empty() { p.ops[k].lines.push(Vec::new()); }
            if let Some(line) = p.ops[k].lines.last_mut() { line.push([at[0], at[1]]); }
        }
        Input::Enter if p.kind == "Image" => {
            if p.file.is_empty() { p.naming = "ImageFile".into(); } else {
                return match write_picture(&p) {
                    Ok(done) => Reply::finish(vec![]).say(done),
                    Err(why) => asked(p, art, title, Some(why)),
                };
            }
        }
        Input::Enter => {
            return match p.mesh(art, false) {
                Ok(mesh) => {
                    let count = p.ops.len();
                    let what = if art { "layer(s)" } else { "operation(s)" };
                    Reply::finish(vec![mesh]).say(format!("{title}: a relief of {count} {what}"))
                }
                Err(why) => asked(p, art, title, Some(why)),
            };
        }
        Input::Text { text } if !p.naming.is_empty() && p.naming != "ImageFile" => {
            let option = std::mem::take(&mut p.naming);
            if let Err(why) = set(&mut p, &option, Some(text.trim())) { error = Some(why); p.naming = option; }
        }
        Input::Text { text } if p.naming == "ImageFile" => {
            p.file = text.trim().trim_matches('"').to_owned();
            p.naming.clear();
            return match write_picture(&p) {
                Ok(done) => Reply::finish(vec![]).say(done),
                Err(why) => { p.file.clear(); asked(p, art, title, Some(why)) }
            };
        }
        Input::Text { text } if p.asking => {
            let path = text.trim().trim_matches('"').to_owned();
            match om9_tools::read_image(&picture_file(&p.resources, &path)) {
                Ok(_) => {
                    let k = p.active;
                    p.ops[k].image = path;
                    p.asking = false;
                }
                Err(why) => error = Some(why),
            }
        }
        Input::Option { name, value } => {
            if let Err(why) = set(&mut p, name, value.as_deref()) {
                error = Some(why);
            }
            if p.picking {
                return Reply::ask(wanted(&p), save(&p)).with_options(adding_options(&p)).want(Want::Objects);
            }
        }
        Input::Text { text } => error = Some(format!("{title} has no option {text}")),
        _ => {}
    }
    asked(p, art, title, error)
}

/// The plane an upright profile curve lies in (drawn in a side view): its height is up.
fn standing(s: &Selected, plane: &Plane) -> Plane {
    let points: Vec<Vec3> = s.points.iter().map(|p| plane.local(*p)).collect();
    let far = points.first().zip(points.last()).map_or([1.0, 0.0, 0.0], |(a, b)| sub(*b, *a));
    let along = if far[0].hypot(far[1]) > 1e-9 { [far[0], far[1], 0.0] } else { [1.0, 0.0, 0.0] };
    let world = |v: Vec3| sub(plane.at(v[0], v[1], v[2]), plane.at(0.0, 0.0, 0.0));
    Plane { origin: points.first().map_or(plane.origin, |p| plane.at(p[0], p[1], p[2])), x: unit(world(along)), y: unit(world([0.0, 0.0, 1.0])) }
}

fn adding_options(p: &Project) -> Vec<OptionToken> {
    let all: Vec<&str> = std::iter::once("Auto").chain(KINDS).collect();
    let mut out = vec![OptionToken::choice("OperationType", if p.adding.is_empty() { "Auto" } else { &p.adding }, &all)];
    let projects = kept(&p.resources, "projects");
    if p.ops.is_empty() && !projects.is_empty() {
        out.push(OptionToken::choice("LoadProject", "", &projects.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    out
}

/// A path, or the name of a project in the library.
fn project_file(resources: &str, name: &str) -> std::path::PathBuf {
    if name.contains(['/', '\\']) || resources.is_empty() { name.into() } else {
        std::path::Path::new(resources).join("projects").join(format!("{}.json", name.trim_end_matches(".json")))
    }
}

/// The textures and stamps of the library, by file name.
pub fn library_pictures(resources: &str) -> Vec<String> {
    if resources.is_empty() { return Vec::new(); }
    let mut names: Vec<String> = ["textures", "stamps"].iter()
        .flat_map(|folder| std::fs::read_dir(std::path::Path::new(resources).join(folder)).into_iter().flatten().flatten())
        .filter(|f| f.path().is_file()).filter_map(|f| f.file_name().into_string().ok()).collect();
    names.sort();
    names.dedup();
    names
}

/// A path, or the name of a picture kept in the Emboss resources.
pub fn picture_file(resources: &str, name: &str) -> std::path::PathBuf {
    let path = std::path::PathBuf::from(name);
    if path.components().count() == 1 && !resources.is_empty() && !path.is_file() {
        for folder in ["textures", "stamps"] {
            for ending in ["", ".png", ".jpg", ".jpeg", ".bmp", ".tif", ".tiff", ".pgm"] {
                let kept = std::path::Path::new(resources).join(folder).join(format!("{name}{ending}"));
                if kept.is_file() { return kept; }
            }
        }
    }
    path
}

/// The names in one folder of the library.
fn kept(resources: &str, folder: &str) -> Vec<String> {
    if resources.is_empty() { return Vec::new(); }
    let mut names: Vec<String> = std::fs::read_dir(std::path::Path::new(resources).join(folder)).into_iter().flatten().flatten()
        .filter_map(|f| f.file_name().to_str()?.strip_suffix(".json").map(str::to_owned)).collect();
    names.sort();
    names
}

fn load_project(resources: &str, path: &str) -> Result<Project, String> {
    let text = std::fs::read_to_string(project_file(resources, path.trim_matches('"'))).map_err(|e| format!("{path}: {e}"))?;
    let kept: Project = serde_json::from_str(&text).map_err(|_| format!("{path} is not an Emboss project"))?;
    if kept.ops.is_empty() { return Err(format!("{path} has no operation")); }
    Ok(Project { picking: false, drawing: false, asking: false, naming: String::new(), profiling: false, active: 0, used: Vec::new(), ..kept })
}

fn set(p: &mut Project, name: &str, value: Option<&str>) -> Result<(), String> {
    let number = |least: f64| -> Result<f64, String> {
        let v = value.and_then(parse_number).filter(|v| v.is_finite()).ok_or(format!("{name} needs a number"))?;
        if v < least { Err(format!("{name} must be {least} or more")) } else { Ok(v) }
    };
    let next = |list: &[&str], now: &str| -> Result<String, String> {
        match value {
            Some(v) => list
                .iter()
                .find(|x| x.eq_ignore_ascii_case(v))
                .map(|x| (*x).to_owned())
                .ok_or(format!("{name} is one of: {}", list.join(", "))),
            None => {
                let at = list.iter().position(|x| *x == now).map_or(0, |i| (i + 1) % list.len());
                Ok(list[at].to_owned())
            }
        }
    };
    let on = |now: bool| value.map_or(!now, |v| v.eq_ignore_ascii_case("yes"));
    let k = p.active.min(p.ops.len().saturating_sub(1));
    match name {
        "Operation" | "Layer" => {
            let names: Vec<&str> = p.ops.iter().map(|o| o.name.as_str()).collect();
            let chosen = next(&names, names[k])?;
            p.active = names.iter().position(|n| *n == chosen).unwrap_or(k);
        }
        "Profile" => {
            let all = p.profiles(&p.ops[k]);
            let all: Vec<&str> = all.iter().map(String::as_str).collect();
            p.ops[k].profile = next(&all, &p.ops[k].profile)?;
        }
        "ProfileCurve" => p.profiling = true,
        "SaveProfile" => {
            let Some(name) = value.map(str::trim).filter(|v| !v.is_empty()) else { p.naming = name.into(); return Ok(()) };
            if name.contains(['/', '\\', ':', '.']) { return Err("a profile name has letters, digits and spaces".into()); }
            if p.ops[k].drawn.is_empty() { return Err("draw a profile first: ProfileCurve".into()); }
            if PROFILES.iter().chain(&["Drawn"]).any(|x| x.eq_ignore_ascii_case(name)) { return Err(format!("{name} is a built-in profile: choose another name")); }
            if p.resources.is_empty() { return Err("there is no Emboss library here".into()); }
            let folder = std::path::Path::new(&p.resources).join("profiles");
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            std::fs::write(folder.join(format!("{name}.json")), serde_json::to_string(&p.ops[k].drawn).unwrap_or_default()).map_err(|e| e.to_string())?;
            p.ops[k].profile = name.into();
        }
        "OperationType" => {
            let op = &p.ops[k];
            // Those that need the same input as the operation has.
            let same: Vec<&str> = match op.kind.as_str() {
                "Brush" | "Smooth" | "CarbonCopyByBrush" => vec!["Brush", "Smooth", "CarbonCopyByBrush"],
                "Geometry" => vec!["Geometry"],
                _ => KINDS.into_iter().filter(|x| match *x {
                    "Geometry" => false,
                    "Revolve" => op.loops.is_empty() && !op.lines.is_empty(),
                    "Texture" | "Stamp" | "CarbonCopy" => op.lines.is_empty(),
                    "ByProfile" | "Extrude" => !op.loops.is_empty() || !op.lines.is_empty(),
                    _ => false,
                }).collect(),
            };
            let kind = next(&same, &op.kind).map_err(|_| format!("OperationType is one of: {} here; add another operation for the others", same.join(", ")))?;
            let op = &mut p.ops[k];
            op.profile = if matches!(kind.as_str(), "ByProfile" | "Revolve") { "Round" } else { "Flat" }.into();
            if op.width <= 0.0 && !op.lines.is_empty() { op.width = 2.0; }
            op.kind = kind;
        }
        "Side" => p.ops[k].down = next(&["Up", "Down"], if p.ops[k].down { "Down" } else { "Up" })? == "Down",
        "Rotation" => p.ops[k].rotation = number(f64::MIN)?,
        "Radius" => p.ops[k].height = number(0.01)?,
        "AutoSmooth" => p.ops[k].smooth_after = on(p.ops[k].smooth_after),
        "DeleteInsideRegion" => p.ops[k].fill_inside = !on(!p.ops[k].fill_inside),
        "DrawStrokes" => { p.drawing = true; p.ops[k].lines.push(Vec::new()); }
        "Undo" => {
            let lines = &mut p.ops[k].lines;
            if lines.last().is_some_and(|l| l.is_empty()) { lines.pop(); }
            if let Some(line) = lines.last_mut() { line.pop(); }
        }
        "ClearStrokes" => p.ops[k].lines.clear(),
        "MoveUp" | "MoveDown" => {
            let other = if name == "MoveUp" { k + 1 } else { k.wrapping_sub(1) };
            if other >= p.ops.len() { return Err(format!("operation {} is already the {}", k + 1, if name == "MoveUp" { "last" } else { "first" })); }
            p.ops.swap(k, other);
            for (i, op) in p.ops.iter_mut().enumerate() { op.name = (i + 1).to_string(); }
            p.active = other;
        }
        "Position" => p.position = next(&POSITIONS, &p.position)?,
        "ImageFile" => match value.map(|v| v.trim_matches('"')).filter(|v| !v.is_empty()) {
            Some(v) => p.file = v.into(),
            None => p.naming = name.into(),
        },
        "SaveProject" => {
            let Some(path) = value.map(|v| v.trim_matches('"')).filter(|v| !v.is_empty()) else { p.naming = name.into(); return Ok(()) };
            let path = project_file(&p.resources, path);
            if let Some(folder) = path.parent() { std::fs::create_dir_all(folder).map_err(|e| e.to_string())?; }
            std::fs::write(&path, serde_json::to_string(p).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        "Height" => p.ops[k].height = number(f64::MIN)?,
        "StartingHeight" => p.ops[k].start = number(f64::MIN)?,
        "Width" => p.ops[k].width = number(0.0)?,
        "Style" => p.ops[k].join = next(&JOINS, &p.ops[k].join)?,
        "Relationship" => p.ops[k].join = next(&RELATIONS, &p.ops[k].join)?,
        "Image" | "LibraryImage" => match value {
            None => p.asking = true,
            Some(v) if v.eq_ignore_ascii_case("none") || v.is_empty() => p.ops[k].image.clear(),
            Some(v) => {
                let path = v.trim_matches('"');
                om9_tools::read_image(&picture_file(&p.resources, path))?;
                p.ops[k].image = path.to_owned();
            }
        },
        "Tiles" => p.ops[k].tiles = number(0.01)?,
        "AddOperation" => {
            p.picking = true;
            p.adding = match value.filter(|v| !v.is_empty()) {
                Some(v) => KINDS.iter().find(|k| k.eq_ignore_ascii_case(v)).map(|k| (*k).to_owned()).ok_or(format!("AddOperation is one of: {}", KINDS.join(", ")))?,
                None => String::new(),
            };
        }
        "RemoveOperation" => {
            if p.ops.len() < 2 {
                return Err("a relief needs at least one operation".into());
            }
            p.ops.remove(k);
            for (i, op) in p.ops.iter_mut().enumerate() {
                op.name = (i + 1).to_string();
            }
            p.active = k.min(p.ops.len() - 1);
        }
        "Type" => p.kind = next(&TYPES, &p.kind)?,
        "Capped" => p.kind = if on(p.kind == "Core") { "Core" } else { "Mesh" }.into(),
        "CapDistance" | "DropDepth" => p.cap = number(0.0)?,
        "DeleteBase" => p.delete_base = on(p.delete_base),
        "BaseWidth" => p.size[0] = number(0.1)?,
        "BaseHeight" => p.size[1] = number(0.1)?,
        "Cells" => p.cells = number(20.0)?.min(MAX_CELLS as f64) as usize,
        _ => return Err(format!("no option {name}")),
    }
    Ok(())
}

/// The options of the active operation and of the whole relief, with a light preview.
fn asked(p: Project, art: bool, title: &str, error: Option<String>) -> Reply {
    let k = p.active.min(p.ops.len() - 1);
    let op = &p.ops[k];
    let mut options = Vec::new();
    if p.ops.len() > 1 {
        let names: Vec<&str> = p.ops.iter().map(|o| o.name.as_str()).collect();
        options.push(OptionToken::choice(if art { "Layer" } else { "Operation" }, &op.name, &names));
    }
    let kind = if art { "ByProfile" } else { op.kind.as_str() };
    let picture = art || matches!(kind, "ByProfile" | "Extrude" | "Texture" | "Stamp" | "CarbonCopy" | "CarbonCopyByBrush");
    if !art { options.push(OptionToken::choice("OperationType", &op.kind, &KINDS)); }
    if kind == "ByProfile" {
        let all = p.profiles(op);
        options.push(OptionToken::choice("Profile", &op.profile, &all.iter().map(String::as_str).collect::<Vec<_>>()));
        options.push(OptionToken::action("ProfileCurve"));
        if op.profile == "Drawn" && !p.resources.is_empty() { options.push(OptionToken::action("SaveProfile")); }
    }
    if kind == "Smooth" {
        options.push(OptionToken::number("Radius", Some(op.height)));
    } else if !matches!(kind, "Geometry" | "Revolve") {
        options.push(OptionToken::number("Height", Some(op.height)));
    }
    if kind == "Geometry" { options.push(OptionToken::choice("Side", if op.down { "Down" } else { "Up" }, &["Up", "Down"])); }
    if !art && kind != "Smooth" {
        options.push(OptionToken::number("StartingHeight", Some(op.start)));
    }
    if op.brushes() || kind == "ByProfile" || (kind == "Extrude" && !op.lines.is_empty()) {
        options.push(OptionToken::number("Width", Some(op.width)));
    }
    if op.brushes() {
        options.push(OptionToken::action("DrawStrokes"));
        if !op.lines.is_empty() { options.push(OptionToken::action("ClearStrokes")); }
    }
    if kind != "Smooth" {
        options.push(if art {
            OptionToken::choice("Relationship", &op.join, &RELATIONS)
        } else {
            OptionToken::choice("Style", &op.join, &JOINS)
        });
    }
    if picture {
        options.push(OptionToken { value: (!op.image.is_empty()).then(|| op.image.clone()), ..OptionToken::action("Image") });
        let library = library_pictures(&p.resources);
        if !library.is_empty() {
            let now = if library.contains(&op.image) { op.image.as_str() } else { "" };
            options.push(OptionToken::choice("LibraryImage", now, &library.iter().map(String::as_str).collect::<Vec<_>>()));
        }
        if !op.image.is_empty() {
            options.push(OptionToken::number("Tiles", Some(op.tiles)));
            options.push(OptionToken::number("Rotation", Some(op.rotation)));
        }
    }
    if !art && kind != "Smooth" { options.push(OptionToken::toggle("AutoSmooth", op.smooth_after)); }
    if op.loops.len() > 1 { options.push(OptionToken::toggle("DeleteInsideRegion", !op.fill_inside)); }
    if p.drawing {
        options.retain(|o| ["Height", "Radius", "Width"].contains(&o.name.as_str()));
        options.push(OptionToken::action("Undo"));
    }
    if art {
        options.push(OptionToken::toggle("Capped", p.kind == "Core"));
        if p.kind == "Core" {
            options.push(OptionToken::number("DropDepth", Some(p.cap)));
        }
    } else if !p.drawing {
        options.push(OptionToken::action("AddOperation"));
        if p.ops.len() > 1 {
            options.push(OptionToken::action("RemoveOperation"));
            options.push(OptionToken::action("MoveUp"));
            options.push(OptionToken::action("MoveDown"));
        }
        options.push(OptionToken::choice("Type", &p.kind, &TYPES));
        if p.kind == "Image" {
            options.push(OptionToken { value: (!p.file.is_empty()).then(|| p.file.clone()), ..OptionToken::action("ImageFile") });
        } else if !matches!(p.kind.as_str(), "Mesh" | "Surface") {
            options.push(OptionToken::number("CapDistance", Some(p.cap)));
        }
        options.push(OptionToken::toggle("DeleteBase", p.delete_base));
        if !p.delete_base {
            options.push(OptionToken::number("BaseWidth", Some(p.size[0])));
            options.push(OptionToken::number("BaseHeight", Some(p.size[1])));
            options.push(OptionToken::choice("Position", &p.position, &POSITIONS));
        }
    }
    if !p.drawing { options.push(OptionToken::number("Cells", Some(p.cells as f64))); }
    if !art && !p.drawing { options.push(OptionToken::action("SaveProject")); }
    let prompt = if p.profiling {
        format!("{title}: select an open curve for the profile, from the edge to the middle. Press Enter when done")
    } else if p.naming == "ImageFile" {
        format!("{title}: type the path of the heightfield picture to write (TIF or PNG)")
    } else if !p.naming.is_empty() {
        format!("{title}: type a name to keep it in the library")
    } else if p.drawing && !p.asking {
        format!("{title}: click the points of a brush stroke. Enter ends the stroke, Enter again when done")
    } else if p.asking {
        format!("{title}: type the path of the picture (PNG, JPG, TIF, BMP), or Enter to leave it")
    } else if art {
        format!("Matrix Art: layer {}. Change its options, or press Enter to create the mesh", op.name)
    } else {
        format!("Emboss: operation {} of {}. Change its options, or press Enter to create the relief", k + 1, p.ops.len())
    };
    let shown = p.mesh(art, true);
    let mut reply = Reply::ask(prompt, save(&p)).with_options(options).want(if p.asking || !p.naming.is_empty() { Want::Number } else if p.profiling { Want::Objects } else if p.drawing { Want::Point } else { Want::Nothing });
    match shown {
        Ok(mesh) => reply = reply.preview(vec![mesh]),
        Err(why) if error.is_none() => return reply.refuse(why),
        Err(_) => {}
    }
    match error {
        Some(why) => reply.refuse(why),
        None => reply,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn square(id: &str, x: f64, y: f64, side: f64) -> Selected {
        let points = vec![[x, y, 0.0], [x + side, y, 0.0], [x + side, y + side, 0.0], [x, y + side, 0.0], [x, y, 0.0]];
        Selected { id: id.into(), kind: "curve".into(), name: id.into(), closed: true, exact: Some(Geo::Polyline { points, closed: false }), ..Default::default() }
    }
    fn feed(command: &str, last: &Reply, input: Input, selection: &[Selected], settings: serde_json::Value) -> Reply {
        step(&Event {
            command: command.into(),
            input,
            state: last.state.clone(),
            plane: Plane::default(),
            selection: selection.to_vec(),
            pick: None,
            settings: serde_json::from_value(settings).unwrap(),
        })
    }
    fn option(name: &str, value: &str) -> Input {
        Input::Option { name: name.into(), value: Some(value.into()) }
    }
    fn volume(reply: &Reply) -> f64 {
        assert!(reply.done, "{} {:?}", reply.prompt, reply.error);
        let Geo::Mesh { vertices, triangles, .. } = &reply.create[0] else { panic!() };
        let mesh = om9_addon_geom::mesh::Mesh { vertices: vertices.clone(), triangles: triangles.clone() };
        assert!(mesh.is_closed());
        mesh.volume()
    }

    #[test]
    fn emboss_adds_operations_one_upon_another() {
        let (a, b) = (square("a", 0.0, 0.0, 6.0), square("b", 1.0, 1.0, 2.0));
        let r = feed(EMBOSS, &Reply::default(), Input::Start, &[], json!({}));
        assert!(r.prompt.contains("operation 1") && r.want == Want::Objects);
        assert!(feed(EMBOSS, &r, Input::Enter, &[], json!({})).error.is_some());
        let r = feed(EMBOSS, &r, Input::Enter, &[a.clone()], json!({}));
        assert_eq!(r.preview.len(), 1, "{:?}", r.error);
        let r = feed(EMBOSS, &r, option("Profile", "flat"), &[a.clone()], json!({}));
        let r = feed(EMBOSS, &r, option("AddOperation", ""), &[a.clone()], json!({}));
        assert!(r.prompt.contains("operation 2"));
        let r = feed(EMBOSS, &r, Input::Enter, &[a.clone(), b.clone()], json!({}));
        let r = feed(EMBOSS, &r, option("Profile", "Flat"), &[], json!({}));
        let r = feed(EMBOSS, &r, option("Style", "Subtract"), &[], json!({}));
        let r = feed(EMBOSS, &r, option("Height", "0.25"), &[], json!({}));
        assert!((volume(&feed(EMBOSS, &r, Input::Enter, &[], json!({}))) - (36.0 * 2.0 - 4.0 * 0.25)).abs() < 1e-3);
        assert!(feed(EMBOSS, &r, option("Style", "Sideways"), &[], json!({})).error.unwrap().contains("Subtract"));
        assert!(feed(EMBOSS, &r, option("Image", "/nowhere.png"), &[], json!({})).error.is_some());
    }

    #[test]
    fn matrix_art_stacks_the_layers_from_the_lowest() {
        let curves = [square("top", 1.0, 1.0, 2.0), square("low", 0.0, 0.0, 6.0)];
        let layers = json!({ HOST_LAYERS: { "top": [11, "Metal 01"], "low": [0, "Creation"] } });
        let mut r = feed(MATRIX_ART, &Reply::default(), Input::Start, &curves, layers.clone());
        assert!(r.prompt.contains("Metal 01"), "{} {:?}", r.prompt, r.error);
        for layer in ["Creation", "Metal 01"] {
            r = feed(MATRIX_ART, &r, option("Layer", layer), &curves, layers.clone());
            r = feed(MATRIX_ART, &r, option("Profile", "Flat"), &curves, layers.clone());
        }
        assert!((volume(&feed(MATRIX_ART, &r, Input::Enter, &curves, layers.clone())) - 40.0).abs() < 1e-3);
        r = feed(MATRIX_ART, &r, option("Relationship", "Cut"), &curves, layers.clone());
        r = feed(MATRIX_ART, &r, option("Height", "3"), &curves, layers.clone());
        assert!((volume(&feed(MATRIX_ART, &r, Input::Enter, &curves, layers)) - 44.0).abs() < 1e-3);
    }

    #[test]
    fn open_and_tilted_curves_are_refused_by_name() {
        let mut open = square("arc 1", 0.0, 0.0, 2.0);
        open.closed = false;
        open.exact = Some(Geo::Polyline { points: vec![[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]], closed: false });
        let r = feed(MATRIX_ART, &Reply::default(), Input::Start, &[open.clone()], json!({}));
        assert!(r.error.unwrap().contains("arc 1 is not closed"));
        // Emboss runs its profile along an open curve.
        let r = feed(EMBOSS, &Reply::default(), Input::Start, &[open], json!({}));
        assert!(r.error.is_none() && r.preview.len() == 1, "{:?}", r.error);
        let mut tilted = square("frame", 0.0, 0.0, 2.0);
        tilted.exact = Some(Geo::Polyline { points: vec![[0.0; 3], [1.0, 0.0, 1.0], [1.0, 1.0, 0.0], [0.0; 3]], closed: true });
        assert!(feed(EMBOSS, &Reply::default(), Input::Start, &[tilted], json!({})).error.unwrap().contains("flat"));
    }

    #[test]
    fn every_operation_type_makes_a_closed_relief() {
        let folder = std::env::temp_dir().join(format!("om9-emboss-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("textures")).unwrap();
        let picture = folder.join("ramp.png");
        om9_tools::write_heightfield(&picture, [3, 2], &[0.0, 0.5, 1.0, 0.0, 0.5, 1.0]).unwrap();
        let picture = picture.to_str().unwrap();
        let set = json!({ RESOURCES: folder.to_str().unwrap() });
        let plate = square("plate", -10.0, -10.0, 20.0);
        let mut r = feed(EMBOSS, &Reply::default(), Input::Start, &[plate.clone()], set.clone());
        r = feed(EMBOSS, &r, option("OperationType", "Extrude"), &[], set.clone());
        let base = volume(&feed(EMBOSS, &r, Input::Enter, &[], set.clone()));
        assert!((base - 800.0).abs() < 1e-6, "{base}");
        // A ball from an open half circle.
        let half: Vec<Vec3> = (0..=64).map(|i| { let a = std::f64::consts::PI * i as f64 / 64.0; [3.0 * a.cos(), 3.0 * a.sin(), 0.0] }).collect();
        let arc = Selected { id: "arc".into(), kind: "curve".into(), name: "arc".into(), exact: Some(Geo::Polyline { points: half, closed: false }), ..Default::default() };
        r = feed(EMBOSS, &r, option("AddOperation", "Revolve"), &[plate.clone()], set.clone());
        assert!(r.prompt.contains("revolve"), "{}", r.prompt);
        r = feed(EMBOSS, &r, Input::Enter, &[plate.clone(), arc.clone()], set.clone());
        let ball = volume(&feed(EMBOSS, &r, Input::Enter, &[], set.clone())) - base;
        assert!((ball - 18.0 * std::f64::consts::PI).abs() < 0.6, "{ball}");
        // A brush stroke of two points, then smoothing of the whole.
        r = feed(EMBOSS, &r, option("AddOperation", "Brush"), &[], set.clone());
        r = feed(EMBOSS, &r, Input::Enter, &[], set.clone());
        assert_eq!(r.want, Want::Point, "{:?}", r.error);
        for point in [[-8.0, -8.0, 0.0], [8.0, -8.0, 0.0]] { r = feed(EMBOSS, &r, Input::Point { point }, &[], set.clone()); }
        r = feed(EMBOSS, &r, Input::Enter, &[], set.clone());
        r = feed(EMBOSS, &r, Input::Enter, &[], set.clone());
        let stroke = volume(&feed(EMBOSS, &r, Input::Enter, &[], set.clone())) - base - ball;
        // Height 0.5, half its width of 2 under an even bell: about 0.5 × 1 × 16.
        assert!((7.5..9.5).contains(&stroke), "{stroke}");
        r = feed(EMBOSS, &r, option("AddOperation", "Smooth"), &[], set.clone());
        r = feed(EMBOSS, &r, Input::Enter, &[], set.clone());
        let soft = volume(&feed(EMBOSS, &r, Input::Enter, &[], set.clone()));
        assert!((soft - base - ball - stroke).abs() < 3.0, "{soft}");
        // An object, its top taken over; and a picture over everything.
        let cube = om9_addon_geom::mesh::cuboid([5.0, 5.0, 0.0], [8.0, 8.0, 3.0]);
        let cube = Selected { id: "cube".into(), kind: "brep".into(), mesh: Some(SelectedMesh { vertices: cube.vertices, triangles: cube.triangles }), ..Default::default() };
        r = feed(EMBOSS, &r, option("AddOperation", ""), &[], set.clone());
        r = feed(EMBOSS, &r, Input::Enter, &[cube], set.clone());
        r = feed(EMBOSS, &r, option("Style", "Absolute"), &[], set.clone());
        let cube = volume(&feed(EMBOSS, &r, Input::Enter, &[], set.clone())) - soft;
        assert!((cube - 9.0 * 2.0).abs() < 1.0, "{cube}");
        r = feed(EMBOSS, &r, option("AddOperation", "CarbonCopy"), &[], set.clone());
        r = feed(EMBOSS, &r, Input::Enter, &[], set.clone());
        r = feed(EMBOSS, &r, Input::Text { text: picture.into() }, &[], set.clone());
        assert!(r.error.is_none(), "{:?}", r.error);
        let all = volume(&feed(EMBOSS, &r, Input::Enter, &[], set.clone())) - soft - cube;
        assert!((all - 200.0).abs() < 3.0, "{all}");
        // Kept as a project, a surface and a picture.
        let file = folder.join("p.json");
        r = feed(EMBOSS, &r, option("SaveProject", file.to_str().unwrap()), &[], set.clone());
        let start = feed(EMBOSS, &Reply::default(), Input::Start, &[], set.clone());
        let back = feed(EMBOSS, &start, option("LoadProject", file.to_str().unwrap()), &[], set.clone());
        assert!(back.prompt.contains(" of 6"), "{} {:?}", back.prompt, back.error);
        let flat = feed(EMBOSS, &back, option("Type", "Surface"), &[], set.clone());
        assert!(matches!(feed(EMBOSS, &flat, Input::Enter, &[], set.clone()).create[0], Geo::Surface { .. }));
        let image = feed(EMBOSS, &back, option("Type", "Image"), &[], set.clone());
        let image = feed(EMBOSS, &image, Input::Enter, &[], set.clone());
        let tif = folder.join("out.tif");
        let image = feed(EMBOSS, &image, Input::Text { text: tif.to_str().unwrap().into() }, &[], set.clone());
        assert!(image.done, "{:?}", image.error);
        assert!(om9_tools::read_image(&tif).unwrap().px.iter().any(|v| *v > 0.99));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_drawn_profile_is_kept_in_the_library() {
        let folder = std::env::temp_dir().join(format!("om9-emboss-profile-{}", std::process::id()));
        let set = json!({ RESOURCES: folder.to_str().unwrap() });
        let r = feed(EMBOSS, &Reply::default(), Input::Start, &[square("a", 0.0, 0.0, 6.0)], set.clone());
        let r = feed(EMBOSS, &r, option("ProfileCurve", ""), &[], set.clone());
        // Upright, as drawn in a side view: a ramp to a level top.
        let points = vec![[0.0, 9.0, 0.0], [1.0, 9.0, 2.0], [2.0, 9.0, 2.0]];
        let side = Selected { id: "side".into(), kind: "curve".into(), points: points.clone(), exact: Some(Geo::Polyline { points, closed: false }), ..Default::default() };
        let r = feed(EMBOSS, &r, Input::Enter, &[side], set.clone());
        assert!(r.error.is_none(), "{:?}", r.error);
        // Height 1: a slope 1.5 wide up to a square of 3, over 1 mm of metal.
        let v = volume(&feed(EMBOSS, &r, Input::Enter, &[], set.clone()));
        assert!((v - 36.0 - (36.0 + 9.0 + 18.0) / 3.0).abs() < 0.3, "{v}");
        let r = feed(EMBOSS, &r, option("SaveProfile", "ramp"), &[], set.clone());
        assert!(r.error.is_none(), "{:?}", r.error);
        let other = feed(EMBOSS, &Reply::default(), Input::Start, &[square("a", 0.0, 0.0, 6.0)], set.clone());
        let other = feed(EMBOSS, &other, option("Profile", "ramp"), &[], set.clone());
        assert!((volume(&feed(EMBOSS, &other, Input::Enter, &[], set)) - v).abs() < 1e-9);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
