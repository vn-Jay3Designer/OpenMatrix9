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
fn pave_builder_auto_pave_and_springs_take_a_tsclay_surface() {
    for code in ["BuilderPaveBuilder", "BuilderPaveDialog", "BuilderGemSprings"] {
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

