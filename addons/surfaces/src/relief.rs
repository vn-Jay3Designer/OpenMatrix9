// SPDX-License-Identifier: LGPL-2.1-or-later
//! Emboss and Matrix Art: reliefs from closed curves, one operation upon another
//! ([`om9_addon_geom::relief`]). Emboss takes its operations one after another; Matrix Art makes
//! one operation of the curves on each layer, the lowest layer first.
use om9_addon_abi::session::*;
use om9_addon_geom::cmd::{load, save};
use om9_addon_geom::eval_geo;
use om9_addon_geom::relief::{Back, JOINS, Join, MAX_CELLS, Op, PROFILES, Picture, Plan, Profile, build};
use serde::{Deserialize, Serialize};

pub const EMBOSS: &str = "EmbossClayEmboss";
pub const MATRIX_ART: &str = "EmbossMatrixArt";

const TYPES: [&str; 4] = ["Core", "Mesh", "Thickness", "Symmetry"];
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
}

impl Project {
    fn plan(&self, art: bool, coarse: bool) -> Result<Plan, String> {
        let mut ops = Vec::with_capacity(self.ops.len());
        for op in &self.ops {
            let (join, trim) = if art {
                let (trim, relation) = op.join.strip_prefix("Trim/").map_or((false, op.join.as_str()), |r| (true, r));
                (match relation { "Cut" => Join::Absolute, "Grid" => Join::Highest, _ => Join::Add }, trim)
            } else {
                (Join::named(&op.join), false)
            };
            let picture = if op.image.is_empty() {
                None
            } else {
                let image = om9_tools::read_image(std::path::Path::new(&op.image))?;
                Some(Picture::new([image.w, image.h], image.px, op.tiles).ok_or("the picture is empty")?)
            };
            ops.push(Op {
                loops: op.loops.clone(),
                profile: Profile::named(&op.profile),
                height: op.height,
                start: op.start,
                width: (op.width > 0.0).then_some(op.width),
                join,
                trim,
                picture,
            });
        }
        let base = (!self.delete_base && !art).then(|| {
            let half = [self.size[0] / 2.0, self.size[1] / 2.0];
            ([-half[0], -half[1]], half)
        });
        let back = match self.kind.as_str() {
            "Mesh" => Back::Open,
            "Thickness" => Back::Thickness(self.cap),
            "Symmetry" => Back::Symmetry(self.cap),
            _ => Back::Core(self.cap),
        };
        Ok(Plan { ops, base, cells: if coarse { self.cells.min(90) } else { self.cells }, back })
    }

    fn mesh(&self, art: bool, coarse: bool) -> Result<Geo, String> {
        let mesh = build(&self.plan(art, coarse)?)?;
        let plane = self.plane.unwrap_or_default();
        let vertices = mesh.vertices.iter().map(|p| plane.at(p[0], p[1], p[2])).collect();
        let mesh = om9_addon_geom::mesh::Mesh { vertices, triangles: mesh.triangles };
        Ok(mesh.geo(if art { "Matrix Art" } else { "Emboss" }, None, None))
    }
}

/// A closed curve on the plane, its corners among the points; or why it can't be used.
fn outline(s: &Selected, plane: &Plane) -> Result<Vec<[f64; 2]>, String> {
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
    if local.len() > 1 && dist(local[0], local[local.len() - 1]) <= size * 1e-6 {
        local.pop();
    } else if !s.closed {
        return Err(format!("{name} is not closed"));
    }
    if local.len() < 3 {
        return Err(format!("{name} is not a closed shape"));
    }
    let (lo, hi) = local.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[2]), hi.max(p[2])));
    if hi - lo > size * 1e-3 {
        return Err(format!("{name} is not flat on the construction plane"));
    }
    Ok(local.iter().map(|p| [p[0], p[1]]).collect())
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
    }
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
            ..Default::default()
        };
    }
    let mut error = None;
    if p.picking {
        let take = matches!(e.input, Input::Enter) || (matches!(e.input, Input::Start) && !e.selection.is_empty());
        if take {
            match picked(e, &mut p) {
                Ok(curves) if art => {
                    p.ops = by_layer(e, curves);
                    p.active = p.ops.len() - 1;
                    p.picking = false;
                }
                Ok(curves) => {
                    let name = (p.ops.len() + 1).to_string();
                    p.ops.push(operation(name, curves.into_iter().map(|c| c.1).collect(), false));
                    p.active = p.ops.len() - 1;
                    p.picking = false;
                }
                // Enter with nothing new goes back to the operations there are.
                Err(_) if !p.ops.is_empty() && !e.selection.iter().any(|s| s.kind == "curve" && !p.used.contains(&s.id)) => p.picking = false,
                Err(why) if matches!(e.input, Input::Enter) || !why.starts_with("select") => error = Some(format!("{title}: {why}")),
                Err(_) => {}
            }
        }
        if p.picking {
            let prompt = if art {
                "Matrix Art: select closed flat curves; each layer makes one level. Press Enter when done".to_owned()
            } else {
                format!("Emboss: select the closed curves of operation {}. Press Enter when done", p.ops.len() + 1)
            };
            let reply = Reply::ask(prompt, save(&p)).want(Want::Objects);
            return match error {
                Some(why) => reply.refuse(why),
                None => reply,
            };
        }
        return asked(p, art, title, None);
    }
    match &e.input {
        Input::Enter if p.asking => p.asking = false,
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
        Input::Text { text } if p.asking => {
            let path = text.trim().trim_matches('"').to_owned();
            match om9_tools::read_image(std::path::Path::new(&path)) {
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
                return Reply::ask(
                    format!("Emboss: select the closed curves of operation {}. Press Enter when done", p.ops.len() + 1),
                    save(&p),
                )
                .want(Want::Objects);
            }
        }
        Input::Text { text } => error = Some(format!("{title} has no option {text}")),
        _ => {}
    }
    asked(p, art, title, error)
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
        "Profile" => p.ops[k].profile = next(&PROFILES, &p.ops[k].profile)?,
        "Height" => p.ops[k].height = number(f64::MIN)?,
        "StartingHeight" => p.ops[k].start = number(f64::MIN)?,
        "Width" => p.ops[k].width = number(0.0)?,
        "Style" => p.ops[k].join = next(&JOINS, &p.ops[k].join)?,
        "Relationship" => p.ops[k].join = next(&RELATIONS, &p.ops[k].join)?,
        "Image" => match value {
            None => p.asking = true,
            Some(v) if v.eq_ignore_ascii_case("none") || v.is_empty() => p.ops[k].image.clear(),
            Some(v) => {
                let path = v.trim_matches('"');
                om9_tools::read_image(std::path::Path::new(path))?;
                p.ops[k].image = path.to_owned();
            }
        },
        "Tiles" => p.ops[k].tiles = number(0.01)?,
        "AddOperation" => p.picking = true,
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
    options.push(OptionToken::choice("Profile", &op.profile, &PROFILES));
    options.push(OptionToken::number("Height", Some(op.height)));
    if !art {
        options.push(OptionToken::number("StartingHeight", Some(op.start)));
    }
    options.push(OptionToken::number("Width", Some(op.width)));
    options.push(if art {
        OptionToken::choice("Relationship", &op.join, &RELATIONS)
    } else {
        OptionToken::choice("Style", &op.join, &JOINS)
    });
    options.push(OptionToken { value: (!op.image.is_empty()).then(|| op.image.clone()), ..OptionToken::action("Image") });
    if !op.image.is_empty() {
        options.push(OptionToken::number("Tiles", Some(op.tiles)));
    }
    if art {
        options.push(OptionToken::toggle("Capped", p.kind == "Core"));
        if p.kind == "Core" {
            options.push(OptionToken::number("DropDepth", Some(p.cap)));
        }
    } else {
        options.push(OptionToken::action("AddOperation"));
        if p.ops.len() > 1 {
            options.push(OptionToken::action("RemoveOperation"));
        }
        options.push(OptionToken::choice("Type", &p.kind, &TYPES));
        if p.kind != "Mesh" {
            options.push(OptionToken::number("CapDistance", Some(p.cap)));
        }
        options.push(OptionToken::toggle("DeleteBase", p.delete_base));
        if !p.delete_base {
            options.push(OptionToken::number("BaseWidth", Some(p.size[0])));
            options.push(OptionToken::number("BaseHeight", Some(p.size[1])));
        }
    }
    options.push(OptionToken::number("Cells", Some(p.cells as f64)));
    let prompt = if p.asking {
        format!("{title}: type the path of the picture (PNG, BMP), or Enter to leave it")
    } else if art {
        format!("Matrix Art: layer {}. Change its options, or press Enter to create the mesh", op.name)
    } else {
        format!("Emboss: operation {} of {}. Change its options, or press Enter to create the relief", k + 1, p.ops.len())
    };
    let shown = p.mesh(art, true);
    let mut reply = Reply::ask(prompt, save(&p)).with_options(options).want(if p.asking { Want::Number } else { Want::Nothing });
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
        let r = feed(EMBOSS, &Reply::default(), Input::Start, &[open], json!({}));
        assert!(r.error.unwrap().contains("arc 1 is not closed"));
        let mut tilted = square("frame", 0.0, 0.0, 2.0);
        tilted.exact = Some(Geo::Polyline { points: vec![[0.0; 3], [1.0, 0.0, 1.0], [1.0, 1.0, 0.0], [0.0; 3]], closed: true });
        assert!(feed(EMBOSS, &Reply::default(), Input::Start, &[tilted], json!({})).error.unwrap().contains("flat"));
    }
}
