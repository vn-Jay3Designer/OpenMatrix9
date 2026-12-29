// SPDX-License-Identifier: LGPL-2.1-or-later
//! Texture Builder: a grey picture as relief on a surface or on one face of a solid. The
//! texture is cut exactly at the trims and runs on without a step across a closed seam.
use om9_addon_abi::session::*;
use om9_addon_geom::cmd::{load, save};
use om9_addon_geom::mesh::Mesh;
use om9_addon_geom::nurbs::{self, Srf};
use om9_addon_geom::relief::{Back, Given, Join, Op, Plan, Profile, build};
use crate::relief::{RESOURCES, library_pictures, picture_file};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const TEXTURE: &str = "TextureBuilder";
const TITLE: &str = "Texture Builder";
const RESOLUTIONS: [(&str, usize); 3] = [("Low", 120), ("Medium", 250), ("High", 500)];
type P2 = [f64; 2];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    /// The face: its surface and trim loops.
    face: Option<(Geo, Vec<Vec<Geo>>)>,
    image: String,
    resources: String,
    asking: bool,
    resolution: String,
    tile: [f64; 2],
    rotation: f64,
    black: f64,
    white: f64,
    flip: bool,
    solid: bool,
    thickness: f64,
}

/// The surface under the pick: the object itself, or the nearest face of a solid.
fn face_of(e: &Event) -> Result<(Geo, Vec<Vec<Geo>>), String> {
    let s = e.selection.iter().rev().find(|s| s.exact.as_ref().is_some_and(|g| matches!(g, Geo::Surface { .. } | Geo::Trimmed { .. } | Geo::Brep { .. })))
        .ok_or("select a surface")?;
    let part = |g: &Geo| match g {
        Geo::Trimmed { surface, loops, .. } if matches!(**surface, Geo::Surface { .. }) => Some(((**surface).clone(), loops.clone())),
        Geo::Surface { .. } => Some((g.clone(), Vec::new())),
        _ => None,
    };
    let picked = s.sub.iter().find_map(|sub| part(sub.exact.as_ref()?));
    if let Some(found) = picked { return Ok(found); }
    let exact = s.exact.as_ref().ok_or("select a surface")?;
    if let Some(found) = part(exact) { return Ok(found); }
    let Geo::Brep { faces, .. } = exact else { return Err("select a surface".into()) };
    let at = e.pick.ok_or("click the face that gets the texture")?;
    let miss = |g: &Geo| Srf::of(match g { Geo::Trimmed { surface, .. } => surface, g => g }).map_or(f64::MAX, |f| { let (s, t) = f.closest_st(at); dist(f.at_st(s, t), at) });
    faces.iter().min_by(|a, b| miss(a).total_cmp(&miss(b))).and_then(part).ok_or("this face cannot take a texture".into())
}

/// Trim loops in the parameter plane; none when they only follow the borders of the surface.
fn trims(f: &Srf, loops: &[Vec<Geo>], closed: [bool; 2]) -> Result<Vec<Vec<P2>>, String> {
    let mut out = Vec::new();
    let mut natural = true;
    for l in loops {
        let mut path: Vec<P2> = Vec::new();
        let mut last: Option<(f64, f64)> = None;
        for c in l {
            for p in nurbs::samples(c, 240) {
                let (s, t) = match last { Some((s, t)) => f.closest_st_near(p, s, t), None => f.closest_st(p) };
                last = Some((s, t));
                natural &= [s, t].iter().any(|v| *v < 1e-4 || *v > 1.0 - 1e-4);
                let mut q = [s, t];
                if let Some(before) = path.last() {
                    for k in 0..2 { if closed[k] { q[k] -= (q[k] - before[k]).round(); } }
                    if (q[0] - before[0]).hypot(q[1] - before[1]) < 1e-9 { continue; }
                }
                path.push(q);
            }
        }
        out.push(path);
    }
    if natural { return Ok(Vec::new()); }
    for path in &out {
        let (Some(a), Some(b)) = (path.first(), path.last()) else { continue };
        if (0..2).any(|k| (a[k] - b[k]).abs() > 0.5) || path.iter().flatten().any(|v| *v < -1e-6 || *v > 1.0 + 1e-6) {
            return Err("the trims cross the seam of this closed surface: move the seam first (Adjust Closed Surface Seam)".into());
        }
    }
    Ok(out)
}

impl State {
    fn mesh(&self, coarse: bool) -> Result<Mesh, String> {
        let (surface, loops) = self.face.as_ref().ok_or("select a surface")?;
        let f = Srf::of(surface).ok_or("this surface cannot take a texture")?;
        // The size of the surface along each direction, and where it closes on itself.
        let long = |along: usize| (0..5).map(|i| {
            let across = (i as f64 + 0.5) / 5.0;
            let at = |x: f64| if along == 0 { f.at_st(x, across) } else { f.at_st(across, x) };
            (0..64).map(|k| dist(at(k as f64 / 64.0), at((k + 1) as f64 / 64.0))).sum::<f64>()
        }).sum::<f64>() / 5.0;
        let size = [long(0), long(1)];
        if size.iter().any(|v| !(*v > 1e-6)) { return Err("the surface has no size".into()); }
        let closed = [0, 1].map(|k| (0..5).all(|i| {
            let x = i as f64 / 4.0;
            let (a, b) = if k == 0 { (f.at_st(0.0, x), f.at_st(1.0, x)) } else { (f.at_st(x, 0.0), f.at_st(x, 1.0)) };
            dist(a, b) < 1e-5
        }));
        let paths = trims(&f, loops, closed)?;
        let whole = paths.is_empty();
        let image = if self.image.is_empty() { None } else { Some(om9_tools::read_image(&picture_file(&self.resources, &self.image))?) };
        let (tile, turn, black, white) = (self.tile, self.rotation.to_radians(), self.black, self.white);
        let quarter = (self.rotation / 90.0 - (self.rotation / 90.0).round()).abs() < 1e-9;
        if whole && closed.iter().any(|c| *c) && image.is_some() && (!quarter || (0..2).any(|k| closed[k] && (tile[k] - tile[k].round()).abs() > 1e-9)) {
            return Err("this surface is closed: use whole numbers for TileX and TileY and a Rotation of 0, 90, 180 or 270, so the texture meets itself".into());
        }
        let height = move |p: P2| {
            let Some(image) = &image else { return white };
            let q = [p[0] / size[0] - 0.5, p[1] / size[1] - 0.5];
            let (sin, cos) = if quarter { let n = ((turn / std::f64::consts::FRAC_PI_2).round() as i64).rem_euclid(4); [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)][n as usize] } else { turn.sin_cos() };
            let q = [(q[0] * cos + q[1] * sin + 0.5) * tile[0], (q[1] * cos - q[0] * sin + 0.5) * tile[1]];
            // Repeats run into each other: the last pixel is followed by the first.
            let repeats = whole && closed.iter().any(|c| *c) || tile.iter().any(|t| (*t - 1.0).abs() > 1e-9);
            let (w, h) = (image.w, image.h);
            let place = |v: f64, n: usize| if repeats { let x = ((v + 1e-12).rem_euclid(1.0)) * n as f64; (x.floor() as usize % n, (x.floor() as usize + 1) % n, x.fract()) } else {
                let x = v.clamp(0.0, 1.0) * (n - 1) as f64;
                (x.floor() as usize, (x.floor() as usize + 1).min(n - 1), x.fract())
            };
            let ((i0, i1, a), (j0, j1, b)) = (place(q[0], w), place(1.0 - q[1], h));
            let px = |i: usize, j: usize| image.px[j * w + i];
            let light = (px(i0, j0) * (1.0 - a) + px(i1, j0) * a) * (1.0 - b) + (px(i0, j1) * (1.0 - a) + px(i1, j1) * a) * b;
            black + (white - black) * light
        };
        let rectangle = vec![vec![[0.0, 0.0], [size[0], 0.0], size, [0.0, size[1]]]];
        let loops = if whole { rectangle } else { paths.into_iter().map(|l| l.into_iter().map(|p| [p[0] * size[0], p[1] * size[1]]).collect()).collect() };
        let op = Op { loops, profile: Profile::Flat, height: 1.0, start: 0.0, width: None, join: Join::Add, trim: false, picture: None, given: Some(Given(Arc::new(height))), smooth: None };
        let cells = RESOLUTIONS.iter().find(|r| r.0 == self.resolution).map_or(250, |r| r.1);
        let back = if self.solid { Back::Core(self.thickness.max(0.01)) } else { Back::Open };
        let flat = build(&Plan { ops: vec![op], base: whole.then_some(([0.0; 2], size)), cells: if coarse { cells.min(110) } else { cells }, back })
            .map_err(|why| why.replace("CapDistance", "Thickness"))?;
        let side = if self.flip { -1.0 } else { 1.0 };
        let near = |v: f64, at: f64| (v - at).abs() < 1e-7;
        // At a closed seam both sides meet: no wall there.
        let seam = |t: &[u32; 3]| (0..2).any(|k| whole && closed[k] && [0.0, size[k]].iter().any(|at| t.iter().all(|i| near(flat.vertices[*i as usize][k], *at))));
        let mut found: std::collections::HashMap<[i64; 3], u32> = Default::default();
        let mut mesh = Mesh { vertices: Vec::with_capacity(flat.vertices.len()), triangles: Vec::with_capacity(flat.triangles.len()) };
        let index: Vec<u32> = flat.vertices.iter().map(|v| {
            let mut st = [v[0] / size[0], v[1] / size[1]].map(|x| x.clamp(0.0, 1.0));
            for k in 0..2 { if whole && closed[k] && st[k] > 1.0 - 1e-9 { st[k] = 0.0; } }
            let p = add(f.at_st(st[0], st[1]), scale(f.normal_st(st[0], st[1]), v[2] * side));
            let key = p.map(|x| (x * 1e6).round() as i64);
            *found.entry(key).or_insert_with(|| { mesh.vertices.push(p); mesh.vertices.len() as u32 - 1 })
        }).collect();
        for t in flat.triangles.iter().filter(|t| !seam(t)) {
            let t = t.map(|i| index[i as usize]);
            if t[0] != t[1] && t[1] != t[2] && t[0] != t[2] { mesh.triangles.push(if self.flip { [t[0], t[2], t[1]] } else { t }); }
        }
        Ok(mesh)
    }
}

pub fn step(e: &Event) -> Reply {
    let mut st: State = load(e);
    if matches!(e.input, Input::Start) || st.resolution.is_empty() {
        st = State { resolution: "Medium".into(), tile: [1.0; 2], white: 0.5, thickness: 1.0, ..Default::default() };
    }
    st.resources = e.settings.get(RESOURCES).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
    let resources = st.resources.clone();
    let mut error = None;
    if st.face.is_none() {
        if !e.selection.is_empty() && matches!(e.input, Input::Start | Input::Selection | Input::Enter) || matches!(e.input, Input::Enter) {
            match face_of(e) {
                Ok(face) => { st.face = Some(face); st.asking = true; }
                Err(why) if !matches!(e.input, Input::Start) => error = Some(format!("{TITLE}: {why}")),
                Err(_) => {}
            }
        }
        if st.face.is_none() {
            let reply = Reply::ask("Texture Builder: select the surface or the face of a solid", save(&st)).want(Want::Objects);
            return match error { Some(why) => reply.refuse(why), None => reply };
        }
        return asked(st, None);
    }
    let picture = |v: &str| -> Result<String, String> {
        let path = v.trim().trim_matches('"').to_owned();
        om9_tools::read_image(&picture_file(&resources, &path)).map(|_| path)
    };
    match &e.input {
        Input::Enter if st.asking => st.asking = false,
        Input::Enter => {
            if st.image.is_empty() { st.asking = true; error = Some(format!("{TITLE}: choose a picture first")); } else {
                return match st.mesh(false) {
                    Ok(mesh) => { let n = mesh.triangles.len(); Reply::finish(vec![mesh.geo("Texture", None, None)]).say(format!("{TITLE}: {n} triangles")) }
                    Err(why) => asked(st, Some(why)),
                };
            }
        }
        Input::Text { text } if st.asking => match picture(text) {
            Ok(path) => { st.image = path; st.asking = false; }
            Err(why) => error = Some(why),
        },
        Input::Text { text } => error = Some(format!("{TITLE} has no option {text}")),
        Input::Option { name, value } => {
            let number = |least: f64| value.as_deref().and_then(parse_number).filter(|v| v.is_finite() && *v >= least).ok_or(format!("{name} needs a number{}", if least > -1e9 { format!(" of {least} or more") } else { String::new() }));
            let on = |now: bool| value.as_deref().map_or(!now, |v| v.eq_ignore_ascii_case("yes"));
            let done = (|| -> Result<(), String> {
                match name.as_str() {
                    "Image" | "LibraryImage" => match value.as_deref().filter(|v| !v.is_empty()) { Some(v) => (st.image, st.asking) = (picture(v)?, false), None => st.asking = true },
                    "Resolution" => {
                        let at = RESOLUTIONS.iter().position(|r| match value { Some(v) => r.0.eq_ignore_ascii_case(v), None => r.0 == st.resolution }).ok_or("Resolution is Low, Medium or High")?;
                        st.resolution = RESOLUTIONS[if value.is_none() { (at + 1) % 3 } else { at }].0.into();
                    }
                    "TileX" => st.tile[0] = number(0.01)?,
                    "TileY" => st.tile[1] = number(0.01)?,
                    "Rotation" => st.rotation = number(f64::MIN)?,
                    "BlackHeight" => st.black = number(f64::MIN)?,
                    "WhiteHeight" => st.white = number(f64::MIN)?,
                    "Flip" => st.flip = on(st.flip),
                    "Solid" => st.solid = on(st.solid),
                    "Thickness" => st.thickness = number(0.01)?,
                    _ => return Err(format!("no option {name}")),
                }
                Ok(())
            })();
            error = done.err();
        }
        _ => {}
    }
    asked(st, error)
}

fn asked(st: State, error: Option<String>) -> Reply {
    let mut options = vec![
        OptionToken { value: (!st.image.is_empty()).then(|| st.image.clone()), ..OptionToken::action("Image") },
        OptionToken::choice("Resolution", &st.resolution, &RESOLUTIONS.map(|r| r.0)),
        OptionToken::number("TileX", Some(st.tile[0])),
        OptionToken::number("TileY", Some(st.tile[1])),
        OptionToken::number("Rotation", Some(st.rotation)),
        OptionToken::number("BlackHeight", Some(st.black)),
        OptionToken::number("WhiteHeight", Some(st.white)),
        OptionToken::toggle("Flip", st.flip),
        OptionToken::toggle("Solid", st.solid),
    ];
    let library = library_pictures(&st.resources);
    if !library.is_empty() {
        let now = if library.contains(&st.image) { st.image.as_str() } else { "" };
        options.insert(1, OptionToken::choice("LibraryImage", now, &library.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    if st.solid { options.push(OptionToken::number("Thickness", Some(st.thickness))); }
    let prompt = if st.asking { "Texture Builder: choose the picture (Image), or type its path" } else { "Texture Builder: change its options, or press Enter to create the texture" };
    let shown = if st.image.is_empty() { None } else { Some(st.mesh(true)) };
    let mut reply = Reply::ask(prompt, save(&st)).with_options(options).want(if st.asking { Want::Number } else { Want::Nothing });
    match shown {
        Some(Ok(mesh)) => reply = reply.preview(vec![mesh.geo("Texture", None, None)]),
        Some(Err(why)) if error.is_none() => return reply.refuse(why),
        _ => {}
    }
    match error { Some(why) => reply.refuse(why), None => reply }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(last: &Reply, input: Input, selection: &[Selected], pick: Option<Vec3>) -> Reply {
        step(&Event { command: TEXTURE.into(), input, state: last.state.clone(), plane: Plane::default(), selection: selection.to_vec(), pick, settings: Default::default() })
    }
    fn option(name: &str, value: &str) -> Input { Input::Option { name: name.into(), value: Some(value.into()) } }
    fn mesh_of(r: &Reply) -> Mesh {
        assert!(r.done, "{} {:?}", r.prompt, r.error);
        let Geo::Mesh { vertices, triangles, .. } = &r.create[0] else { panic!() };
        Mesh { vertices: vertices.clone(), triangles: triangles.clone() }
    }
    fn picture() -> String {
        let path = std::env::temp_dir().join(format!("om9-texture-{:?}-{}.png", std::thread::current().id(), std::process::id()));
        let light: Vec<f64> = (0..64 * 64).map(|i| f64::from(u8::from((i % 64) / 16 % 2 == 0))).collect();
        om9_tools::write_heightfield(&path, [64, 64], &light).unwrap();
        path.to_str().unwrap().to_owned()
    }
    fn sheet(trim: bool) -> Selected {
        let surface = Geo::Surface { degree: [1, 1], size: [2, 2], points: vec![[0.0, 0.0, 0.0], [0.0, 10.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]], weights: vec![], knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]] };
        let circle = Geo::Circle { center: [5.0, 5.0, 0.0], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], radius: 4.0 };
        let exact = if trim { Geo::Trimmed { surface: Box::new(surface), loops: vec![vec![circle]], display: None } } else { surface };
        Selected { id: "s".into(), kind: "surface".into(), exact: Some(exact), ..Default::default() }
    }

    #[test]
    fn a_picture_stands_on_a_sheet_and_stops_at_its_trims() {
        let image = picture();
        for (trim, area) in [(false, 100.0), (true, std::f64::consts::PI * 16.0)] {
            let r = feed(&Reply::default(), Input::Start, &[sheet(trim)], None);
            let r = feed(&r, Input::Text { text: image.clone() }, &[], None);
            assert!(r.preview.len() == 1, "{:?}", r.error);
            let r = feed(&r, option("Solid", "Yes"), &[], None);
            let m = mesh_of(&feed(&r, Input::Enter, &[], None));
            assert!(m.is_closed());
            // Half black at 0, half white at 0.5, on a plate of 1.
            assert!((m.volume() - area * 1.25).abs() < area * 0.03, "{} {area}", m.volume());
        }
    }

    #[test]
    fn a_closed_band_has_no_seam() {
        let ring = om9_addon_geom::solids::tube(&om9_addon_geom::solids::Axes { o: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], z: [0.0, 0.0, 1.0] }, 8.0, 9.0, 0.0, 5.0).unwrap();
        let Geo::Brep { faces, .. } = &ring else { panic!("{ring:?}") };
        let side = faces.iter().find(|f| Srf::of(match f { Geo::Trimmed { surface, .. } => surface, g => g }).is_some_and(|f| dist(f.at_st(0.0, 0.5), f.at_st(1.0, 0.5)) < 1e-6 || dist(f.at_st(0.5, 0.0), f.at_st(0.5, 1.0)) < 1e-6)).unwrap().clone();
        let picked = Selected { id: "r".into(), kind: "brep".into(), exact: Some(side), ..Default::default() };
        let r = feed(&Reply::default(), Input::Start, &[picked], None);
        let r = feed(&r, Input::Text { text: picture() }, &[], None);
        let r = feed(&r, option("Solid", "Yes"), &[], None);
        assert!(feed(&r, option("TileX", "2.5"), &[], None).error.is_some() || feed(&r, option("TileY", "2.5"), &[], None).error.is_some());
        let m = mesh_of(&feed(&r, Input::Enter, &[], None));
        assert!(m.is_closed());
    }
}
