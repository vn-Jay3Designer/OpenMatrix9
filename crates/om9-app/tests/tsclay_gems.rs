// SPDX-License-Identifier: LGPL-2.1-or-later
//! Stones on TSClay objects through the real controller: OM9's own gem tools hand a TSClay
//! target over to the OM9 Matrix add-on's commands, which place the stones on the cage's
//! smooth limit surface. Both ways in are covered: the TSClay object selected before the
//! command, and clicked at the command's surface step.
use om9_addon_abi::session::{Geo, session_json};
use om9_addon_geom::subd::limit::PickedSurface;
use om9_addons::host::{Host, HostConfig, InstallOptions, Startup, build_package};
use om9_addons::manifest::RuntimeKind;
use om9_addons::runtime::{LoadRequest, Runtime};
use om9_app::addons::FeatureName;
use om9_app::session::{Controller, InvocationOrigin};
use om9_core::budget::Limits;
use om9_core::geometry::Geometry;
use om9_core::identity::ObjectId;
use om9_core::model::Document;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

struct InProcess;
impl Runtime for InProcess {
    fn load(&mut self, req: &LoadRequest) -> Result<Vec<String>, String> {
        Ok(req.manifest.commands.iter().map(|c| c.id.clone()).collect())
    }
    fn unload(&mut self, _id: &str) {}
    fn session(&mut self, _id: &str, event: &[u8]) -> Result<Vec<u8>, String> {
        let (code, out) = session_json::<om9_matrix::Matrix>(event);
        if code == 0 { Ok(out) } else { Err(String::from_utf8_lossy(&out).into()) }
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn features() -> Vec<(String, Option<String>)> {
    let v: serde_json::Value = serde_json::from_str(include_str!("../assets/features.json")).unwrap();
    v.as_array()
        .unwrap()
        .iter()
        .map(|f| (f["id"].as_str().unwrap().to_owned(), f["command"].as_str().map(str::to_owned)))
        .collect()
}

fn host(tmp: &Path) -> Arc<Mutex<Host>> {
    let catalog = om9_app::addons::catalog().unwrap();
    let mut h = Host::new(HostConfig::new(om9_app::addons::om9_version(), catalog.clone(), tmp.join("config")));
    h.register_runtime(RuntimeKind::Python, Box::new(InProcess));
    h.startup(&Startup::default());
    let stage = tmp.join("stage-matrix");
    fs::create_dir_all(stage.join("icons")).unwrap();
    let addon = repo().join("addons/matrix/addon");
    let manifest = fs::read_to_string(addon.join("om9_addon.toml"))
        .unwrap()
        .replace("@PLATFORM@", "any")
        .replace("runtime = \"native\"", "runtime = \"python\"")
        .replace("@ENTRY@", "entry.bin");
    fs::write(stage.join("om9_addon.toml"), manifest).unwrap();
    fs::write(stage.join("entry.bin"), b"in-process").unwrap();
    for dir in ["icons", "lang"] {
        fs::create_dir_all(stage.join(dir)).unwrap();
        for e in fs::read_dir(addon.join(dir)).unwrap() {
            let e = e.unwrap().path();
            fs::copy(&e, stage.join(dir).join(e.file_name().unwrap())).unwrap();
        }
    }
    let (_, zip) = build_package(&stage, Some(&catalog)).unwrap_or_else(|e| panic!("{e:?}"));
    let path = tmp.join("matrix.zip");
    fs::write(&path, zip).unwrap();
    let r = h.install_zip(&path, &InstallOptions { enable: true, ..Default::default() }).unwrap();
    assert!(r.enabled, "{:?}", r.warnings);
    h.set_setting("om9_matrix", "language", "en").unwrap();
    Arc::new(Mutex::new(h))
}

/// A controller with the add-on and one 8 mm TSClay box standing on the world origin.
fn with_tsclay_box(name: &str) -> (Controller, ObjectId, PathBuf) {
    with_tsclay_box_and(name, Vec::new())
}

/// [`with_tsclay_box`] in a document that already holds `extra`.
fn with_tsclay_box_and(name: &str, extra: Vec<om9_core::model::Entity>) -> (Controller, ObjectId, PathBuf) {
    let tmp = std::env::temp_dir().join(format!("om9-tsclay-gems-{name}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    let feats = features();
    let names: Vec<FeatureName> = feats.iter().map(|(id, c)| FeatureName { id, command: c.as_deref() }).collect();
    let mut document = Document::new("tsclay gems");
    let known: Vec<ObjectId> = extra.iter().map(|e| e.id).collect();
    for e in extra {
        document.entities.insert(e.id, e);
    }
    let mut c = Controller::new(document, Limits::default()).unwrap();
    c.attach_addons(host(&tmp), &names);
    c.run_addon_command("TSClayBox").unwrap();
    for k in ["cbx_size_x", "cbx_size_y", "cbx_size_z"] {
        c.set_builder_value(k, om9_addons::settings::SettingValue::Float(8.0)).unwrap();
    }
    c.session_point([0.0, 0.0, 0.0]).unwrap();
    c.submit("").unwrap();
    assert!(c.addon_session().is_none(), "{}", c.prompt_text());
    let id = *c.document().entities.keys().find(|id| !known.contains(id)).unwrap();
    assert!(om9_core::model::is_tspline_box_cage(&c.document().entities[&id]));
    c.select_objects(&[]).unwrap();
    (c, id, tmp)
}

/// The TSClay object's smooth surface, as the add-on sees it.
fn limit_of(c: &Controller, id: ObjectId) -> std::rc::Rc<om9_addon_geom::subd::limit::LimitMesh> {
    let e = &c.document().entities[&id];
    let Geometry::Mesh(m) = &e.geometry else { panic!() };
    let payload: serde_json::Value =
        serde_json::from_str(&e.extension(om9_core::model::TSPLINE_BOX_CAGE_SLOT).unwrap().payload).unwrap();
    let g = Geo::Cage {
        name: String::new(),
        vertices: m.vertices.iter().map(|p| e.placement.point(*p).unwrap()).collect(),
        faces: m.faces.clone(),
        sharpness: payload.get("sharpness").cloned(),
        smooth: true,
        layer: None,
    };
    om9_addon_geom::subd::limit::cage_limit(&g).unwrap()
}

/// The stones and their girdle centres (world mm, the document is in mm).
fn gems(c: &Controller) -> Vec<(ObjectId, [f64; 3])> {
    c.document()
        .entities
        .iter()
        .filter_map(|(id, e)| {
            let g: serde_json::Value = serde_json::from_str(&e.extension(om9_core::model::GEM_EXTENSION_SLOT)?.payload).ok()?;
            let at = g.get("center").or_else(|| g.pointer("/frame/origin"))?.as_array()?.clone();
            let local = [at[0].as_f64()?, at[1].as_f64()?, at[2].as_f64()?];
            Some((*id, e.placement.point(local).ok()?))
        })
        .collect()
}

fn active(c: &Controller) -> String {
    c.addon_session().map(|s| s.code.clone()).unwrap_or_default()
}

fn assert_on_limit(c: &Controller, id: ObjectId, at: [f64; 3]) {
    let limit = limit_of(c, id);
    let (q, _) = PickedSurface::Limit(limit).closest(at, None).unwrap();
    let d = om9_addon_abi::session::dist(q, at);
    assert!(d < 1e-6, "stone at {at:?} is {d} mm off the smooth surface");
}

#[test]
fn gem_on_surface_clicked_on_a_tsclay_object_places_on_its_smooth_surface() {
    let (mut c, cube, tmp) = with_tsclay_box("click");
    // Clicked in the top view: the CPlane point drops straight onto the top.
    c.activate_view("Looking Down").unwrap();
    c.dispatch("BuilderGemOnSurface", InvocationOrigin::Menu).unwrap();
    assert!(c.gem_placement_session().is_some(), "OM9's own Gem on Surface opens first");
    // The surface step takes the TSClay object (before: "Pick a surface or B-rep face").
    c.gem_placement_pick_target(cube).unwrap();
    assert!(c.gem_placement_session().is_none());
    assert_eq!(active(&c), "BuilderGemOnSurface", "{}", c.prompt_text());
    c.session_point([0.5, 0.3, 0.0]).unwrap();
    c.submit("").unwrap();
    assert!(c.addon_session().is_none(), "{}", c.prompt_text());
    let g = gems(&c);
    assert_eq!(g.len(), 1);
    assert_on_limit(&c, cube, g[0].1);
    // On top of the smooth surface, which sits under the cage's flat top (8 mm).
    assert!(g[0].1[2] > 6.0 && g[0].1[2] < 8.0, "{:?}", g[0].1);
    fs::remove_dir_all(&tmp).unwrap();
}

#[test]
fn gem_on_surface_typed_with_a_tsclay_object_selected_runs_on_it() {
    let (mut c, cube, tmp) = with_tsclay_box("typed");
    c.select_objects(&[cube]).unwrap();
    c.submit("gvGemOnSurface").unwrap();
    assert_eq!(active(&c), "BuilderGemOnSurface", "{}", c.prompt_text());
    c.session_point([-1.0, 0.5, 0.0]).unwrap();
    c.session_point([1.0, -0.5, 0.0]).unwrap();
    c.submit("").unwrap();
    let g = gems(&c);
    assert_eq!(g.len(), 2);
    for (_, at) in &g {
        assert_on_limit(&c, cube, *at);
    }
    fs::remove_dir_all(&tmp).unwrap();
}

#[test]
fn pave_builder_and_springs_take_a_tsclay_surface() {
    for code in ["BuilderPaveBuilder", "BuilderGemSprings"] {
        let (mut c, cube, tmp) = with_tsclay_box(code);
        c.dispatch(code, InvocationOrigin::Menu).unwrap();
        assert!(c.gem_pave_session().is_some(), "{code}: OM9's own tool opens first");
        if !c.gem_pave_needs_surface() {
            c.gem_pave_request_surface().unwrap();
        }
        c.gem_pave_pick_surface(cube).unwrap();
        assert!(c.gem_pave_session().is_none(), "{code}");
        assert_eq!(active(&c), code, "{}", c.prompt_text());
        if code == "BuilderPaveBuilder" {
            c.session_point([0.0, 0.0, 0.0]).unwrap();
            c.session_point([2.0, 0.0, 0.0]).unwrap();
            c.submit("").unwrap();
            let g = gems(&c);
            assert_eq!(g.len(), 2, "{}", c.prompt_text());
            for (_, at) in &g {
                assert_on_limit(&c, cube, *at);
            }
        }
        c.cancel();
        fs::remove_dir_all(&tmp).unwrap();
    }
}

#[test]
fn prong_on_surface_clicked_on_a_tsclay_object_runs_on_it() {
    let (mut c, cube, tmp) = with_tsclay_box("prong-click");
    assert!(c.selected().is_empty());
    c.dispatch("BuilderProngOnSurface", InvocationOrigin::Menu).unwrap();
    assert!(c.addon_session().is_none(), "OM9's own Prong on Surface opens first");
    assert!(c.prompt_text().contains("Select a surface"), "{}", c.prompt_text());
    c.prong_pick_object(cube).unwrap();
    assert_eq!(active(&c), "BuilderProngOnSurface", "{}", c.prompt_text());
    fs::remove_dir_all(&tmp).unwrap();
}

#[test]
fn gem_splop_takes_its_stones_onto_a_tsclay_object() {
    let stone = om9_core::gem::GemRecord::new(om9_core::gem::GemSpec::round(1.5, 0.93).unwrap())
        .entity(None)
        .unwrap();
    let stone_id = stone.id;
    let (mut c, cube, tmp) = with_tsclay_box_and("splop", vec![stone]);
    c.select_objects(&[stone_id]).unwrap();
    c.dispatch("BuilderGVDGemSplop", InvocationOrigin::Menu).unwrap();
    assert!(c.gem_placement_session().is_some(), "{}", c.prompt_text());
    c.gem_placement_pick_target(cube).unwrap();
    assert_eq!(active(&c), "BuilderGVDGemSplop", "{}", c.prompt_text());
    assert!(c.prompt_text().contains("splop points"), "{}", c.prompt_text());
    let before = gems(&c).len();
    c.session_point([0.0, 0.0, 0.0]).unwrap();
    c.submit("").unwrap();
    let after = gems(&c);
    assert!(after.len() > before, "{}", c.prompt_text());
    fs::remove_dir_all(&tmp).unwrap();
}

#[test]
fn prong_and_bead_on_surface_take_a_tsclay_object() {
    for code in ["BuilderProngOnSurface", "BuilderBeadOnSurface"] {
        let (mut c, cube, tmp) = with_tsclay_box(code);
        c.select_objects(&[cube]).unwrap();
        c.dispatch(code, InvocationOrigin::Menu).unwrap();
        assert_eq!(active(&c), code, "{}", c.prompt_text());
        let before = c.document().entities.len();
        c.session_point([0.0, 0.0, 0.0]).unwrap();
        c.submit("").unwrap();
        assert!(c.document().entities.len() > before, "{code}: {}", c.prompt_text());
        c.cancel();
        fs::remove_dir_all(&tmp).unwrap();
    }
}


// ---- Clicks from Perspective and other oblique views --------------------------------------
// A click lands where the line of sight under the cursor meets the object, as in Matrix. The
// viewport hands a command the CPlane point under the cursor; before, the add-on dropped that
// point straight down the CPlane normal, so from an oblique view the stone went far from the
// spot under the cursor (Box top clicked at (1, -1, 4) put the bead at (-3.41, 3.38, 4)).

use om9_addon_abi::session::{add, dist, scale, sub, unit};
use om9_scene::workspace::ViewId;

/// The oblique views the tests click from: the default Perspective view, a low perspective
/// from the other side, and a tilted parallel view.
fn oblique_cameras() -> Vec<(&'static str, om9_scene::camera::Camera)> {
    use om9_scene::camera::Camera;
    vec![
        ("perspective", om9_scene::workspace::Workspace::default_camera(ViewId::Perspective)),
        ("low perspective", Camera::perspective([28., -12., 9.], [0., 0., 3.], [0., 0., 1.], 0.6).unwrap()),
        ("tilted parallel", Camera::orthographic([60., -20., 30.], [0., 0., 4.], [0., 0., 1.], 41.).unwrap()),
    ]
}

/// Puts `camera` on the active view (Perspective view, Top CPlane) and returns the point of
/// the CPlane (world z = 0) under the cursor when the cursor is over `at`.
fn look(c: &mut Controller, camera: &om9_scene::camera::Camera, at: [f64; 3]) -> [f64; 3] {
    c.activate_view("Perspective").unwrap();
    c.workspace.views.get_mut(&ViewId::Perspective).unwrap().camera = camera.clone();
    let direction = match camera.projection {
        om9_scene::camera::Projection::Perspective { .. } => unit(sub(at, camera.eye)),
        om9_scene::camera::Projection::Orthographic { .. } => unit(sub(camera.target, camera.eye)),
    };
    let q = add(at, scale(direction, -at[2] / direction[2]));
    assert!(q[2].abs() < 1e-9);
    q
}

/// Spots on the TSClay box's smooth surface that the oblique views see: on its top, on its
/// right side and on its front.
fn visible_spots(c: &Controller, cube: ObjectId) -> Vec<[f64; 3]> {
    let limit = PickedSurface::Limit(limit_of(c, cube));
    [[1.0, -1.0, 9.0], [5.0, 0.5, 4.0], [0.5, -5.0, 3.0]]
        .iter()
        .map(|&p| limit.closest(p, None).unwrap().0)
        .collect()
}

/// The middle of the box around an object's display mesh (world mm).
fn centre_of(c: &Controller, id: ObjectId) -> [f64; 3] {
    let e = &c.document().entities[&id];
    let m = match &e.geometry {
        Geometry::Mesh(m) => m,
        // With the solid kernel the prong or bead is an exact solid.
        #[cfg(feature = "occt-brep")]
        Geometry::Brep(b) => {
            let [x0, y0, z0, x1, y1, z1] = om9_kernel::creation::measure(b, c.coordinator().limits()).unwrap().bounds_mm;
            return e.placement.point([(x0 + x1) / 2.0, (y0 + y1) / 2.0, (z0 + z1) / 2.0]).unwrap();
        }
        _ => panic!("expected a solid"),
    };
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    for v in &m.vertices {
        let p = e.placement.point(*v).unwrap();
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    scale(add(lo, hi), 0.5)
}

fn new_objects(c: &Controller, before: &[ObjectId]) -> Vec<ObjectId> {
    c.document().entities.keys().filter(|id| !before.contains(id)).copied().collect()
}

#[test]
fn stones_land_under_the_cursor_on_a_tsclay_object_clicked_from_oblique_views() {
    for (view, camera) in oblique_cameras() {
        for code in ["BuilderGemOnSurface", "BuilderPaveBuilder"] {
            let (mut c, cube, tmp) = with_tsclay_box(code);
            let spots = visible_spots(&c, cube);
            c.select_objects(&[cube]).unwrap();
            c.dispatch(code, InvocationOrigin::Menu).unwrap();
            if c.gem_pave_session().is_some() {
                c.gem_pave_pick_surface(cube).unwrap();
            }
            assert_eq!(active(&c), code, "{}", c.prompt_text());
            for at in &spots {
                let q = look(&mut c, &camera, *at);
                c.session_point(q).unwrap();
            }
            c.submit("").unwrap();
            let g = gems(&c);
            assert_eq!(g.len(), spots.len(), "{code} from {view}: {}", c.prompt_text());
            for at in &spots {
                let near = g.iter().map(|(_, p)| dist(*p, *at)).fold(f64::MAX, f64::min);
                assert!(near < 1e-3, "{code} from {view}: no stone at {at:?} ({near} mm off): {g:?}");
            }
            for (_, p) in &g {
                assert_on_limit(&c, cube, *p);
            }
            fs::remove_dir_all(&tmp).unwrap();
        }
    }
}

#[test]
fn splop_puts_its_stone_under_the_cursor_from_an_oblique_view() {
    for (view, camera) in oblique_cameras() {
        let stone = om9_core::gem::GemRecord::new(om9_core::gem::GemSpec::round(1.5, 0.93).unwrap())
            .entity(None)
            .unwrap();
        let stone_id = stone.id;
        let (mut c, cube, tmp) = with_tsclay_box_and("splop-oblique", vec![stone]);
        let at = visible_spots(&c, cube)[1];
        c.select_objects(&[stone_id]).unwrap();
        c.dispatch("BuilderGVDGemSplop", InvocationOrigin::Menu).unwrap();
        c.gem_placement_pick_target(cube).unwrap();
        assert_eq!(active(&c), "BuilderGVDGemSplop", "{}", c.prompt_text());
        let before: Vec<ObjectId> = c.document().entities.keys().copied().collect();
        let q = look(&mut c, &camera, at);
        c.session_point(q).unwrap();
        c.submit("").unwrap();
        let placed: Vec<[f64; 3]> =
            gems(&c).into_iter().filter(|(id, _)| !before.contains(id)).map(|(_, p)| p).collect();
        assert!(!placed.is_empty(), "{view}: {}", c.prompt_text());
        let near = placed.iter().map(|p| dist(*p, at)).fold(f64::MAX, f64::min);
        assert!(near < 1e-3, "Splop from {view}: stone {near} mm from {at:?}: {placed:?}");
        fs::remove_dir_all(&tmp).unwrap();
    }
}

#[test]
fn prongs_and_beads_land_under_the_cursor_on_a_tsclay_object_from_oblique_views() {
    for (view, camera) in oblique_cameras() {
        for code in ["BuilderProngOnSurface", "BuilderBeadOnSurface"] {
            let (mut c, cube, tmp) = with_tsclay_box(code);
            let at = visible_spots(&c, cube)[1];
            c.select_objects(&[cube]).unwrap();
            c.dispatch(code, InvocationOrigin::Menu).unwrap();
            assert_eq!(active(&c), code, "{}", c.prompt_text());
            let before: Vec<ObjectId> = c.document().entities.keys().copied().collect();
            let q = look(&mut c, &camera, at);
            c.session_point(q).unwrap();
            c.submit("").unwrap();
            let made = new_objects(&c, &before);
            assert_eq!(made.len(), 1, "{code} from {view}: {}", c.prompt_text());
            // The right side faces +x: the prong / bead stands on the spot, along that side's
            // normal (it sits above it by part of its size, never on the far side of the box).
            let m = centre_of(&c, made[0]);
            let off = sub(m, at);
            let along = off[0];
            let across = (off[1] * off[1] + off[2] * off[2]).sqrt();
            assert!(across < 0.05 && along > -0.05 && along < 1.5, "{code} from {view}: at {m:?}, spot {at:?}");
            fs::remove_dir_all(&tmp).unwrap();
        }
    }
}

/// A plain 8 x 8 x 4 box standing on the origin (a closed mesh object, not TSClay).
fn plain_box() -> om9_core::model::Entity {
    let corners = std::array::from_fn(|i| {
        [if i & 1 == 0 { -4.0 } else { 4.0 }, if i & 2 == 0 { -4.0 } else { 4.0 }, if i & 4 == 0 { 0.0 } else { 4.0 }]
    });
    let quads = om9_core::cage::box_mesh(corners);
    let mut tris = Vec::new();
    for f in &quads.faces {
        tris.push(vec![f[0], f[1], f[2]]);
        tris.push(vec![f[0], f[2], f[3]]);
    }
    om9_core::model::Entity::new("box", Geometry::Mesh(om9_core::geometry::Mesh { faces: tris, ..quads }), None)
}

#[test]
fn auto_pave_azure_and_prongs_work_from_what_is_selected_before_or_after() {
    let solid = plain_box();
    let box_id = solid.id;
    let ring = om9_core::geometry::Curve::Circle {
        center: [0.0, 0.0, 4.0], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], radius: 3.0,
        domain: [0.0, std::f64::consts::TAU], angle_domain: None,
    };
    let ring = om9_core::model::Entity::new("ring", Geometry::Curve(ring), None);
    let ring_id = ring.id;
    // Selected first, or clicked one after the other in the command; with and without a border.
    for before in [true, false] {
        for picks in [vec![box_id], vec![ring_id, box_id]] {
            let (mut c, _cube, tmp) = with_tsclay_box_and("auto-pave", vec![solid.clone(), ring.clone()]);
            if before { c.select_objects(&picks).unwrap(); }
            c.dispatch("BuilderPaveDialog", InvocationOrigin::Menu).unwrap();
            assert!(c.gem_pave_session().is_none(), "one panel from start to end");
            if !before {
                for id in &picks {
                    c.select_root(Some(*id), c.addon_collects_objects()).unwrap();
                    c.refresh_addon_session();
                }
            }
            c.submit("").unwrap();
            let stones = gems(&c);
            assert!(stones.len() > 6, "{} {}", stones.len(), c.prompt_text());
            assert!(stones.iter().all(|(_, p)| (p[2] - 4.0).abs() < 1e-6));
            assert!(picks.len() == 1 || stones.iter().all(|(_, p)| p[0].hypot(p[1]) < 3.0));
            let ids: Vec<ObjectId> = stones.iter().map(|(id, _)| *id).collect();
            for code in ["BuilderPaveProngBuilder", "BuilderPaveAzureBuilder"] {
                let count = c.document().entities.len();
                c.select_objects(if before { &ids } else { &[] }).unwrap();
                c.dispatch(code, InvocationOrigin::Menu).unwrap();
                assert_eq!(active(&c), code);
                if !before {
                    c.select_objects(&ids).unwrap();
                    c.refresh_addon_session();
                }
                c.submit("").unwrap();
                assert!(c.document().entities.len() >= count + ids.len(), "{code}: {}", c.prompt_text());
            }
            fs::remove_dir_all(&tmp).unwrap();
        }
    }
}

#[test]
fn pave_builder_and_springs_take_a_solid_and_pave_across_its_faces() {
    // Before, they took only loose surfaces: a solid's face was refused at the surface step.
    let solid = plain_box();
    let box_id = solid.id;
    for code in ["BuilderPaveBuilder", "BuilderGemSprings"] {
        let (mut c, _cube, tmp) = with_tsclay_box_and("pave-solid", vec![solid.clone()]);
        c.dispatch(code, InvocationOrigin::Menu).unwrap();
        assert!(c.gem_pave_session().is_some(), "{code}: OM9's own tool opens first");
        if !c.gem_pave_needs_surface() {
            c.gem_pave_request_surface().unwrap();
        }
        c.gem_pave_pick_surface(box_id).unwrap();
        assert_eq!(active(&c), code, "{}", c.prompt_text());
        if code == "BuilderPaveBuilder" {
            // A stone on the top and one on the front, clicked from Perspective.
            let camera = om9_scene::workspace::Workspace::default_camera(ViewId::Perspective);
            let spots = [[1.0, -1.0, 4.0], [0.5, -4.0, 2.0]];
            for at in spots {
                let q = look(&mut c, &camera, at);
                c.session_point(q).unwrap();
            }
            c.submit("").unwrap();
            let g = gems(&c);
            assert_eq!(g.len(), 2, "{}", c.prompt_text());
            for at in spots {
                let near = g.iter().map(|(_, p)| dist(*p, at)).fold(f64::MAX, f64::min);
                assert!(near < 1e-3, "no stone at {at:?}: {g:?}");
            }
        }
        c.cancel();
        fs::remove_dir_all(&tmp).unwrap();
    }
}

#[test]
fn bead_on_a_plain_box_lands_under_the_cursor_from_perspective() {
    // The case from the hands-on test: a plain 8 x 8 x 4 box, its top clicked at (1, -1, 4).
    let solid = plain_box();
    let box_id = solid.id;
    for ((view, camera), snapped) in oblique_cameras().into_iter().flat_map(|v| [(v.clone(), false), (v, true)]) {
        let (mut c, _cube, tmp) = with_tsclay_box_and("bead-box", vec![solid.clone()]);
        // Only the plain box is the target (the helper's TSClay box stays unselected).
        c.select_objects(&[box_id]).unwrap();
        c.dispatch("BuilderBeadOnSurface", InvocationOrigin::Menu).unwrap();
        assert_eq!(active(&c), "BuilderBeadOnSurface", "{}", c.prompt_text());
        let before: Vec<ObjectId> = c.document().entities.keys().copied().collect();
        let at = [1.0, -1.0, 4.0];
        let q = look(&mut c, &camera, at);
        if snapped {
            // An object snap took a point 0.6 mm aside on the box's hidden bottom: the bead
            // still goes under the cursor (the report: it caught a hidden edge, 0.6 mm off).
            c.set_session_cursor(Some(q));
            c.session_point(add(q, [0.6, 0.0, 0.0])).unwrap();
        } else {
            c.session_point(q).unwrap();
        }
        c.submit("").unwrap();
        let made = new_objects(&c, &before);
        assert_eq!(made.len(), 1, "{view}: {}", c.prompt_text());
        let m = centre_of(&c, made[0]);
        assert!(dist([m[0], m[1], 0.0], [1.0, -1.0, 0.0]) < 1e-3 && m[2] >= 4.0 - 1e-6, "{view} (snapped {snapped}): bead at {m:?}");
        fs::remove_dir_all(&tmp).unwrap();
    }
}

// ---- Clay commands that pick a face, edge or point of the cage ------------------------------
// They picked along the CPlane normal through the CPlane point, so in Perspective a click on
// the front face near the top took another face (Extrude pushed out the left side).

/// The TSClay object's cage points (world mm).
fn cage_points(c: &Controller) -> Vec<[f64; 3]> {
    let e = c
        .document()
        .entities
        .values()
        .find(|e| om9_core::model::is_tspline_box_cage(e))
        .expect("the TSClay object");
    let Geometry::Mesh(m) = &e.geometry else { panic!("expected a cage") };
    m.vertices.iter().map(|p| e.placement.point(*p).unwrap()).collect()
}

/// Runs a Clay face edit with nothing selected, clicking `at` from `camera`, and gives the
/// cage points before and after.
fn clay_face_edit(code: &str, camera: Option<&om9_scene::camera::Camera>, at: [f64; 3]) -> (Vec<[f64; 3]>, Vec<[f64; 3]>) {
    let (mut c, cube, tmp) = with_tsclay_box(code);
    let before = cage_points(&c);
    c.select_objects(&[cube]).unwrap();
    c.run_addon_command(code).unwrap();
    assert_eq!(active(&c), code, "{}", c.prompt_text());
    let q = match camera {
        Some(camera) => look(&mut c, camera, at),
        None => {
            c.activate_view("Looking Down").unwrap();
            [at[0], at[1], 0.0]
        }
    };
    c.session_point(q).unwrap();
    c.submit(if code == "TSClayExtrude" { "1" } else { "0.25" }).unwrap();
    if c.addon_session().is_some() {
        c.submit("").unwrap();
    }
    assert!(c.addon_session().is_none(), "{code}: {}", c.prompt_text());
    let after = cage_points(&c);
    fs::remove_dir_all(&tmp).unwrap();
    (before, after)
}

/// The points an edit added to the cage.
fn added(before: &[[f64; 3]], after: &[[f64; 3]]) -> Vec<[f64; 3]> {
    after.iter().filter(|p| !before.iter().any(|q| dist(**p, *q) < 1e-9)).copied().collect()
}

fn span(points: &[[f64; 3]], k: usize) -> (f64, f64) {
    points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p[k]), hi.max(p[k])))
}

#[test]
fn clay_extrude_and_inset_take_the_face_under_the_cursor_in_perspective() {
    let (_, cube, tmp) = with_tsclay_box("front-spot");
    let c0 = with_tsclay_box("front-spot-2");
    let limit = PickedSurface::Limit(limit_of(&c0.0, c0.1));
    // The front face near the top, and the right side, as the report clicked them.
    let front = limit.closest([2.0, -5.0, 6.5], None).unwrap().0;
    let right = limit.closest([5.0, 2.0, 6.0], None).unwrap().0;
    let _ = (cube, fs::remove_dir_all(&tmp), fs::remove_dir_all(&c0.2));
    for (view, camera) in oblique_cameras() {
        // Extrude: the new points stand 1 mm out in front of the front face, around the spot.
        let (before, after) = clay_face_edit("TSClayExtrude", Some(&camera), front);
        let new = added(&before, &after);
        assert!(!new.is_empty(), "{view}: nothing extruded");
        let front_y = span(&before, 1).0;
        assert!(new.iter().all(|p| (p[1] - (front_y - 1.0)).abs() < 1e-6), "Extrude from {view} took another face: {new:?}");
        let (x0, x1) = span(&new, 0);
        let (z0, z1) = span(&new, 2);
        assert!(x0 <= front[0] && front[0] <= x1 && z0 <= front[2] && front[2] <= z1, "Extrude from {view}: face {new:?} is not under {front:?}");
        // Inset: the new points lie on the right side's face, around the spot.
        let (before, after) = clay_face_edit("TSClayInset", Some(&camera), right);
        let new = added(&before, &after);
        let right_x = span(&before, 0).1;
        assert!(!new.is_empty() && new.iter().all(|p| (p[0] - right_x).abs() < 1e-6), "Inset from {view} took another face: {new:?}");
        let (y0, y1) = span(&new, 1);
        let (z0, z1) = span(&new, 2);
        assert!(y0 <= right[1] && right[1] <= y1 && z0 <= right[2] && right[2] <= z1, "Inset from {view}: face {new:?} is not around {right:?}");
    }
    // The top view still takes the top face under the cursor.
    let (before, after) = clay_face_edit("TSClayExtrude", None, [2.0, -2.0, 8.0]);
    let top_z = span(&before, 2).1;
    let new = added(&before, &after);
    assert!(!new.is_empty() && new.iter().all(|p| (p[2] - (top_z + 1.0)).abs() < 1e-6), "top view: {new:?}");
}

/// The same on an exact solid (a B-rep box): Pavé Builder takes it and paves its top and front.
#[cfg(feature = "occt-brep")]
#[test]
fn pave_builder_paves_across_the_faces_of_an_exact_solid() {
    let (mut c, cube, tmp) = with_tsclay_box("pave-brep");
    c.solid_box_dimensions([20.0, 0.0, 0.0], 8.0, 8.0, 4.0, om9_scene::camera::CPlane::world_xy()).unwrap();
    let solid = *c.document().entities.keys().find(|id| **id != cube).unwrap();
    assert!(matches!(c.document().entities[&solid].geometry, Geometry::Brep(_)));
    c.select_objects(&[]).unwrap();
    c.dispatch("BuilderPaveBuilder", InvocationOrigin::Menu).unwrap();
    if !c.gem_pave_needs_surface() {
        c.gem_pave_request_surface().unwrap();
    }
    c.gem_pave_pick_surface(solid).unwrap();
    assert_eq!(active(&c), "BuilderPaveBuilder", "{}", c.prompt_text());
    let camera = om9_scene::camera::Camera::perspective([55., -35., 35.], [20., 0., 0.], [0., 0., 1.], 0.6).unwrap();
    let spots = [[21.0, -1.0, 4.0], [20.5, -4.0, 2.0]];
    for at in spots {
        let q = look(&mut c, &camera, at);
        c.session_point(q).unwrap();
    }
    c.submit("").unwrap();
    let g = gems(&c);
    assert_eq!(g.len(), 2, "{}", c.prompt_text());
    for at in spots {
        let near = g.iter().map(|(_, p)| dist(*p, at)).fold(f64::MAX, f64::min);
        assert!(near < 0.02, "no stone at {at:?}: {g:?}");
    }
    fs::remove_dir_all(&tmp).unwrap();
}

// ---- TSClay primitives measure what was typed ------------------------------------------------
// A sphere of radius 5 showed only about 8.4 mm across: the cage stood on the typed sphere and
// its smooth surface shrank inside. The typed sizes now are the smooth surface's.

#[test]
fn tsclay_primitives_measure_what_was_typed_on_their_smooth_surface() {
    let cases: [(&str, &[(&str, f64)], [f64; 3], [f64; 3]); 6] = [
        ("TSClaySphere", &[("csp_radius", 5.0)], [-5.0, -5.0, -5.0], [5.0, 5.0, 5.0]),
        ("TSClayBox", &[("cbx_size_x", 10.0), ("cbx_size_y", 8.0), ("cbx_size_z", 6.0)], [-5.0, -4.0, 0.0], [5.0, 4.0, 6.0]),
        ("TSClayCylinder", &[("ccy_radius", 3.0), ("ccy_height", 6.0)], [-3.0, -3.0, 0.0], [3.0, 3.0, 6.0]),
        ("TSClayCone", &[("ccn_radius", 3.0), ("ccn_height", 6.0)], [-3.0, -3.0, 0.0], [3.0, 3.0, 6.0]),
        ("TSClayTorus", &[("cto_radius", 8.0), ("cto_tube_radius", 1.5)], [-9.5, -9.5, -1.5], [9.5, 9.5, 1.5]),
        ("TSClayPlane", &[("cpl_size_x", 10.0), ("cpl_size_y", 8.0)], [-5.0, -4.0, 0.0], [5.0, 4.0, 0.0]),
    ];
    for (code, values, lo, hi) in cases {
        let (mut c, cube, tmp) = with_tsclay_box(code);
        c.activate_view("Looking Down").unwrap();
        c.run_addon_command(code).unwrap();
        for (k, v) in values {
            c.set_builder_value(k, om9_addons::settings::SettingValue::Float(*v)).unwrap();
        }
        c.session_point([0.0, 0.0, 0.0]).unwrap();
        c.submit("").unwrap();
        assert!(c.addon_session().is_none(), "{code}: {}", c.prompt_text());
        let id = *c.document().entities.keys().find(|id| **id != cube && om9_core::model::is_tspline_box_cage(&c.document().entities[id])).unwrap();
        let limit = limit_of(&c, id);
        let (mut a, mut b) = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in &limit.mesh.vertices {
            for k in 0..3 {
                a[k] = a[k].min(p[k]);
                b[k] = b[k].max(p[k]);
            }
        }
        for k in 0..3 {
            assert!((a[k] - lo[k]).abs() < 0.02 && (b[k] - hi[k]).abs() < 0.02, "{code}: smooth surface spans {a:?}..{b:?}, typed {lo:?}..{hi:?}");
        }
        fs::remove_dir_all(&tmp).unwrap();
    }
}

/// The TSClay object's cage faces.
fn cage_face_count(c: &Controller) -> usize {
    let e = c.document().entities.values().find(|e| om9_core::model::is_tspline_box_cage(e)).expect("the TSClay object");
    let Geometry::Mesh(m) = &e.geometry else { panic!("expected a cage") };
    m.faces.len()
}

// Windows test of 7d1b6384: TSClayKnife clicked on the top face in Perspective left the box at
// 24 faces (the cut plane ran down the CPlane normal through the CPlane points, behind the
// box); the same line in the Top view gave 32.
#[test]
fn clay_knife_cuts_where_the_line_is_drawn_in_perspective() {
    let (c0, cube0, tmp0) = with_tsclay_box("knife-limit");
    let limit = PickedSurface::Limit(limit_of(&c0, cube0));
    let faces0 = cage_face_count(&c0);
    let _ = fs::remove_dir_all(&tmp0);
    let mut views: Vec<(&str, Option<om9_scene::camera::Camera>)> = vec![("top", None)];
    views.extend(oblique_cameras().into_iter().map(|(v, cam)| (v, Some(cam))));
    for (view, camera) in views {
        // Two spots on the top as this view sees them: where its line of sight toward
        // (-1.5, ±1.5) on the top first meets the smooth surface.
        let spot = |y: f64| {
            let aim = limit.ray_hit([-1.5, y, 50.0], [0.0, 0.0, -1.0]).unwrap().0;
            match &camera {
                None => aim,
                Some(cam) => {
                    let d = match cam.projection {
                        om9_scene::camera::Projection::Perspective { .. } => unit(sub(aim, cam.eye)),
                        om9_scene::camera::Projection::Orthographic { .. } => unit(sub(cam.target, cam.eye)),
                    };
                    limit.ray_hit(add(aim, scale(d, -100.0)), d).unwrap().0
                }
            }
        };
        let (a, b) = (spot(-1.5), spot(1.5));
        let (mut c, cube, tmp) = with_tsclay_box("knife");
        c.select_objects(&[cube]).unwrap();
        c.run_addon_command("TSClayKnife").unwrap();
        assert_eq!(active(&c), "TSClayKnife", "{}", c.prompt_text());
        for at in [a, b] {
            let q = match &camera {
                Some(cam) => look(&mut c, cam, at),
                None => {
                    c.activate_view("Looking Down").unwrap();
                    [at[0], at[1], 0.0]
                }
            };
            c.session_point(q).unwrap();
        }
        if c.addon_session().is_some() {
            c.submit("").unwrap();
        }
        assert!(c.addon_session().is_none(), "{view}: {}", c.prompt_text());
        let faces = cage_face_count(&c);
        assert!(faces > faces0, "{view}: nothing cut ({faces} faces)");
        // The new points on the top lie on the drawn line (seen from above: through a and b).
        let pts = cage_points(&c);
        let top_z = pts.iter().map(|p| p[2]).fold(f64::MIN, f64::max);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let off = |p: &[f64; 3]| ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / dx.hypot(dy);
        let cut: Vec<_> = pts.iter().filter(|p| (p[2] - top_z).abs() < 1e-6 && off(p) < 0.05).collect();
        assert!(cut.len() >= 3, "{view}: the cut does not cross the top under the line {a:?}-{b:?}: {pts:?}");
        println!("{view}: {faces0} -> {faces} faces, line {a:?} - {b:?}");
        let _ = fs::remove_dir_all(&tmp);
    }
}

// Windows test of 7d1b6384: Clay Create Isocurves on a TSClay box drew a curve that bulged out
// of the smooth surface and went below z = 0 (it was fitted through the cage points).
#[test]
fn clay_create_isocurves_lie_on_the_smooth_surface() {
    let mut views: Vec<(&str, Option<om9_scene::camera::Camera>)> = vec![("top", None)];
    views.extend(oblique_cameras().into_iter().map(|(v, cam)| (v, Some(cam))));
    for (view, camera) in views {
        let (mut c, cube, tmp) = with_tsclay_box("iso");
        let limit = PickedSurface::Limit(limit_of(&c, cube));
        // An edge of the cage seen on the top: near the middle of the top's smooth surface.
        let at = limit.ray_hit([0.3, 0.0, 50.0], [0.0, 0.0, -1.0]).unwrap().0;
        let before: Vec<ObjectId> = c.document().entities.keys().copied().collect();
        c.select_objects(&[cube]).unwrap();
        c.run_addon_command("TSClayCreateIsocurves").unwrap();
        let q = match &camera {
            Some(cam) => look(&mut c, cam, at),
            None => {
                c.activate_view("Looking Down").unwrap();
                [at[0], at[1], 0.0]
            }
        };
        c.session_point(q).unwrap();
        if c.addon_session().is_some() {
            c.submit("").unwrap();
        }
        assert!(c.addon_session().is_none(), "{view}: {}", c.prompt_text());
        let new = new_objects(&c, &before);
        assert_eq!(new.len(), 1, "{view}: one curve");
        let Geometry::Curve(curve) = &c.document().entities[&new[0]].geometry else { panic!("{view}: not a curve") };
        let pts = om9_core::curve_ops::sample_curve(curve, 400, &Limits::default()).unwrap();
        let mut worst: f64 = 0.0;
        for p in &pts {
            assert!(p[2] > -1e-3, "{view}: the curve goes below the box ({p:?})");
            let on = limit.closest(*p, None).unwrap().0;
            worst = worst.max(dist(*p, on));
        }
        println!("{view}: {} samples, worst gap {worst:.4} mm", pts.len());
        assert!(worst < 0.02, "{view}: the curve leaves the smooth surface by {worst} mm");
        let _ = fs::remove_dir_all(&tmp);
    }
}

// 2026-12-29: the user chose rings that come out at the size picked. Clayoo puts the inner cage
// points on the finger circle and its smooth inside comes out 0.4-1.3 mm smaller.
fn inside_diameter(c: &Controller, id: ObjectId) -> f64 {
    let limit = limit_of(c, id);
    2.0 * limit.mesh.vertices.iter().map(|p| p[0].hypot(p[2])).fold(f64::INFINITY, f64::min)
}

/// TSClay Ring and Signet Ring through the panel (values set as the panel does) and through
/// typed options (the command line, which OM9's MCP om9_command also types into): the smooth
/// inside is the size picked.
#[test]
fn tsclay_rings_come_out_at_the_size_picked() {
    use om9_addons::settings::SettingValue as V;
    for (code, p) in [("TSClayRing", "clr"), ("TSClaySignetRing", "cls")] {
        for (size, extra) in [("4", vec![]), ("7", vec![("top_width", 6.0), ("top_height", 2.5)]), ("12", vec![("bottom_thickness", 1.2)])] {
            let (mut c, cube, tmp) = with_tsclay_box(&format!("{code}-{size}"));
            c.submit(code).unwrap();
            assert!(c.addon_builder().is_some(), "{code}: {}", c.prompt_text());
            c.set_builder_value(&format!("{p}_size"), V::Str(size.into())).unwrap();
            for (k, v) in &extra {
                let _ = c.set_builder_value(&format!("{p}_{k}"), V::Float(*v));
            }
            c.refresh_builder_preview();
            c.refresh_addon_session();
            c.accept_addon_builder().unwrap();
            let id = *c.document().entities.keys().find(|id| **id != cube && om9_core::model::is_tspline_box_cage(&c.document().entities[id])).expect("the ring");
            let d = 17.35 + (size.parse::<f64>().unwrap() - 7.0) * 0.8128;
            let got = inside_diameter(&c, id);
            println!("{code} size {size} {extra:?}: inside {got:.4} mm, size {d:.4} mm");
            assert!((got - d).abs() < 0.01, "{code} size {size}: inside {got} mm, wanted {d} mm");
            let _ = fs::remove_dir_all(&tmp);
        }
        // Typed: the command, then Diameter=19 and Enter.
        let (mut c, cube, tmp) = with_tsclay_box(&format!("{code}-typed"));
        c.submit(code).unwrap();
        c.submit("Diameter=19").unwrap();
        c.submit("").unwrap();
        if c.addon_builder().is_some() {
            c.accept_addon_builder().unwrap();
        }
        let id = *c.document().entities.keys().find(|id| **id != cube && om9_core::model::is_tspline_box_cage(&c.document().entities[id])).expect("the typed ring");
        let got = inside_diameter(&c, id);
        println!("{code} typed Diameter=19: inside {got:.4} mm");
        assert!((got - 19.0).abs() < 0.01, "{code} typed Diameter=19: inside {got} mm");
        let _ = fs::remove_dir_all(&tmp);
    }
}
