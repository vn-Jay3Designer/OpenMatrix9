// SPDX-License-Identifier: LGPL-2.1-or-later
//! AutoCheckMenu: runs every command of the Builder menu and of TSClay, one after the other,
//! each in its own scratch document (the user's document is never touched), and reports
//! whether it ran, what it made and how long each step took.
//!
//! A command is fed what it asks for: a curve when it works on a curve, a TSClay cage (with a
//! face, then an edge, then the whole cage picked) when it edits a cage, points when it asks
//! for points, Enter when it waits for one, and the panel's own values when it opens a panel.
use crate::addons::{FeatureName, SharedHost};
use crate::session::Controller;
use om9_core::model::Document;
use std::time::Instant;

/// What one command did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It ran and changed the document (or the selection, for selection tools).
    Pass,
    /// It started but stopped waiting for input the check cannot give.
    NeedsInput,
    /// It refused, failed or crashed.
    Fail,
}

#[derive(Debug, Clone)]
pub struct CheckRow {
    pub group: &'static str,
    pub code: String,
    pub outcome: Outcome,
    pub detail: String,
    pub start_ms: f64,
    pub preview_ms: f64,
    pub finish_ms: f64,
    pub new_objects: usize,
    /// The drawing the command left could not be saved and opened again unchanged.
    pub save_error: Option<String>,
}

impl CheckRow {
    pub fn total_ms(&self) -> f64 {
        self.start_ms + self.preview_ms + self.finish_ms
    }
    /// Slower than a user would accept for one step (start, a preview, Enter).
    pub fn slow(&self) -> bool {
        self.start_ms.max(self.preview_ms).max(self.finish_ms) > 1500.0
    }
}

/// The Builder menu: Matrix 9's 16 builders and the two Matrix Gold additions.
pub const BUILDER_MENU: &[&str] = &[
    "BuilderEternity",
    "BuilderSignet",
    "TSClaySignetRing",
    "TSClayRing",
    "TextOnCurve",
    "BuilderRaised",
    "BuilderAwardRingBuilder",
    "Builder_Rope",
    "BuilderJump",
    "BuilderFreeFormKnot",
    "BuilderKnot",
    "BuilderPatternBuilder",
    "BuilderNautilusBuilder",
    "BuilderMillWork",
    "BuilderMillArea",
    "BuilderMillWorkC",
    "BuilderBailCreator",
    "BuilderGallery",
];

/// TSClay commands that are not checked: the Hub opens a panel only, and the axis picker is
/// part of the gumball.
/// `OthersSaveStyle` writes to the user's own style library.
const SKIP: &[&str] = &["TSClayHub", "TSClayGumballAxis", "AutoCheckMenu", "OthersSaveStyle"];

/// TSClay commands that change a mode or a setting, not the model: running to the end is
/// their pass (Edit Item turns cage editing on, Set/Reset Plane move the TSClay working
/// plane, Selection Sets stores the selection).
const STATE_ONLY: &[&str] = &["TSClayEditItem", "TSClaySetPlane", "TSClayResetPlane", "TSClaySelectionSets"];

/// TSClay commands that build from a curve.
const FROM_CURVE: &[&str] = &["TSClayPipe", "TSClayRevolve", "TSClayFromCurve"];

/// TSClay commands that build from several curves: how many parallel curves they get.
const FROM_CURVES: &[(&str, usize)] = &[
    ("TSClayLoft", 3),
    ("TSClayFrom2Curves", 2),
    ("TSClaySweep1Rail", 2),
    ("TSClaySweep2Rails", 3),
];

/// TSClay commands that work on a cage and a curve together.
const CAGE_AND_CURVE: &[&str] = &["TSClayExtrudeAlongCurve", "TSClayMatch"];

/// TSClay commands that build a new cage with their own panel.
const PRIMITIVES: &[&str] = &[
    "TSClayBox",
    "TSClaySphere",
    "TSClayCylinder",
    "TSClayCone",
    "TSClayTorus",
    "TSClayPlane",
    "TSClayRing",
    "TSClaySignetRing",
];

/// Every command the check runs, with its menu: the Builder menu, then each TSClay command
/// the installed add-ons provide.
pub fn menu_codes(host: &SharedHost) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = BUILDER_MENU.iter().map(|c| ("Builder", (*c).to_owned())).collect();
    let mut tsclay: Vec<String> = host
        .lock()
        .map(|h| h.bound_commands().into_iter().map(|(code, _, _)| code).collect())
        .unwrap_or_default();
    tsclay.retain(|c| c.starts_with("TSClay") && !SKIP.contains(&c.as_str()));
    tsclay.sort();
    tsclay.dedup();
    out.extend(tsclay.into_iter().map(|c| ("TSClay", c)));
    // The Curve, Surface and Solid menus (Matrix 9 / Rhino 5 commands), as the menu lists them.
    for (group, list) in [("Curve", crate::menu_catalog::CURVE), ("Surface", crate::menu_catalog::SURFACE), ("Solid", crate::menu_catalog::SOLID)] {
        out.extend(list.iter().filter(|c| !SKIP.contains(c)).map(|c| (group, (*c).to_owned())));
    }
    for (group, list) in [("Transform", crate::menu_catalog::TRANSFORM), ("Tools", crate::menu_catalog::TOOLS), ("Gem", crate::menu_catalog::GEMS),
        ("Setting", crate::menu_catalog::SETTING), ("Cutter", crate::menu_catalog::CUTTERS)] {
        out.extend(list.iter().filter(|c| !SKIP.contains(c)).map(|c| (group, (*c).to_owned())));
    }
    out
}

/// What a Curve, Surface or Solid command is given before it starts (Matrix way: selected
/// first), built with the menu's own commands so the inputs are what a user would have.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Scene {
    /// Nothing: a drawing command (points only).
    Empty,
    /// One open wavy curve.
    Curve,
    /// One closed curve (a rectangle).
    Closed,
    /// Two open curves side by side.
    TwoCurves,
    /// Two closed curves that overlap.
    TwoClosed,
    /// Three open curves one above the other (Loft).
    ThreeCurves,
    /// Two curves each way meeting at their ends (Curve Network).
    Network,
    /// A rail along X and a profile across its start (Sweep, Rail Revolve).
    RailProfile,
    /// One wavy surface (a loft of three curves).
    Surface,
    /// Two surfaces apart (Blend, Match, Tween).
    TwoSurfaces,
    /// A flat surface and an upright one crossing it (Fillet, Chamfer …).
    CrossingSurfaces,
    /// Two flat surfaces sharing an edge (Merge).
    AdjacentSurfaces,
    /// Two lines meeting at a corner (Fillet, Chamfer curves).
    Corner,
    /// Two rails and a cross section joining them (Sweep 2 Rails).
    TwoRails,
    /// A surface and a curve above it (Project, Pullback …).
    SurfaceCurve,
    /// One box.
    Solid,
    /// Two overlapping boxes (Booleans).
    TwoSolids,
    /// One round stone.
    Gem,
    /// Three stones along a line, touching.
    ThreeGems,
}

fn scene_for(code: &str) -> Scene {
    use Scene::*;
    match code {
        "OthersCurveRebuild" | "CurveCurveEditToolsRefitToTolerance" | "CurveOffsetCurve" | "CurveExtendCurveExtendCurve"
        | "CurvePointObjectMarkCurveStart" | "CurvePointObjectMarkCurveEnd" | "CurveFreeFormContinueInterpCurve"
        | "OthersCurveDivideCurve" | "CurveFreeFormContinueCurve" | "CurveConvertCurveToLines" | "CurveCurveEditToolsSoftEdit"
        | "CurveFilletCorners" | "SolidPipe" | "SolidGVDMultiPipe" | "SolidSphereAroundCurve" | "SurfaceGVDExtrudeAll"
        | "SurfaceRevolve" => Curve,
        "CurveCurveEditToolsAdjustClosedCurveSeam" | "SurfacePlanarCurves" | "SolidExtrudePlanarCurveStraight" | "SolidGVDAllExtrude"
        | "SolidSlab" => Closed,
        "CurveFilletCurves" | "CurveChamferCurves" => Corner,
        "SurfaceSweepSweep2Rails" => TwoRails,
        "SurfaceSurfaceEditToolsMerge" => AdjacentSurfaces,
        "SurfaceFilletSurfaces" | "SurfaceVariableFilletBlendChamferVariableFilletSurfaces" | "SurfaceChamferSurfaces"
        | "SurfaceVariableFilletBlendChamferVariableChamferSurfaces" | "SurfaceVariableFilletBlendChamferVariableBlendSurfaces" => CrossingSurfaces,
        "CurveBlendCurvesBlendCurves" | "CurveBlendCurvesBlendCrv" | "CurveBlendCurvesArcBlend" | "CurveTweenCurves" | "CurveCurveEditToolsMatch" | "CurveCurveFrom2Views" | "BuilderCrv2ViewHistory"
        | "CurveCurveFromObjectsIntersectTwoSets" | "SurfaceEdgeCurves" => TwoCurves,
        "CurveCurveEditToolsCurveBoolean" => TwoClosed,
        "SurfaceCurveNetwork" => Network,
        "SurfaceLoft" | "SurfacePatch" | "CurveCrossSectionProfiles" | "SolidSphereTangenttoCurves" => ThreeCurves,
        "SurfaceSweepSweep1Rail" | "SurfaceSweepSweep2Rails" | "SurfaceSweepSweepMultiRail" | "SurfaceRailRevolve"
        | "BuilderFourProfileSweep" | "SurfaceSweepProfileSweep" => RailProfile,
        "OthersSurfaceRebuild" | "SurfaceSurfaceEditToolsShrinkTrimmedSurface" | "SurfaceSurfaceEditToolsUntrim" | "SurfaceOffsetSurface"
        | "SurfaceVariableOffsetSurface" | "SurfaceSurfaceEditToolsSplitatIsocurve" | "SurfaceExtendSurface" | "SurfaceUnrollDevelopableSrf"
        | "SurfaceSmash" | "SurfaceSurfaceEditToolsSoftEdit" | "SurfaceSurfaceEditToolsAdjustClosedSurfaceSeam"
        | "SurfaceSurfaceEditToolsSetSurfaceTangent" | "SurfaceSurfaceEditToolsRefittoTolerance" | "CurveCurveFromObjectsExtractIsocurve"
        | "CurveGVExtractIsocurve" | "CurveCurveFromObjectsCreateUVCurves"
        | "CurveCurveFromObjectsDuplicateBorder" | "CurveCurveFromObjectsSilhouette" | "CurveCurveFromObjectsExtractWireframe"
        | "CurveCurveFromObjectsSection" | "CurveFreeFormInterpolateonSurface" | "CurveFreeFormSketchonSurface" | "BuilderPolylineOnSurface"
        | "SurfaceDrape" | "SolidCapPlanarHoles" | "SurfacePlaneCuttingPlane" => Surface,
        "SurfaceBlendSurface" | "SurfaceSurfaceEditToolsMatch" | "SurfaceTweenSurfaces" | "SolidCreateSolid" => TwoSurfaces,
        "CurveCurveFromObjectsPullback" | "CurveCurveFromObjectsProject" | "CurveOffsetOffsetCrvOnSrf" | "CurveCurveFromObjectsApplyUVCurves"
        | "SurfaceExtrudeCurveNormalToSurface" | "CurveOffsetOffsetCrvNormalToSurface" | "CurveCurveFromObjectsIntersection" => SurfaceCurve,
        "CurveCurveFromObjectsDuplicateEdge" | "SolidExtractSurface" | "SolidFilletEdgeFilletEdge" | "SolidShell" | "SolidSolidEditToolsHolesMakeHole"
        | "SolidSolidEditToolsHolesArrayHole" | "SolidSolidEditToolsHolesArrayHolePolar" | "SolidSolidEditToolsHolesMoveHole"
        | "SolidSolidEditToolsFacesMoveFace" | "SolidPtOn" | "SolidBoss" | "SolidRib" => Solid,
        "SolidUnion" | "SolidDifference" | "SolidIntersection" | "SolidBooleanTwoObjects" | "SolidBooleanSplit" => TwoSolids,
        _ => Empty,
    }
}

/// Points the Builder and TSClay commands are given.
const BUILDER_POINTS: [[f64; 3]; 6] = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 8.0, 0.0], [0.0, 8.0, 0.0], [5.0, 4.0, 3.0], [2.0, 2.0, 0.0]];

/// Points a drawing command is given, in order (corners, a radius, a height …).
const DRAW_POINTS: [[f64; 3]; 7] = [[0.0, 0.0, 0.0], [10.0, 6.0, 0.0], [4.0, 9.0, 0.0], [-3.0, 5.0, 0.0], [5.0, 4.0, 6.0], [2.0, -3.0, 0.0], [8.0, -2.0, 0.0]];

/// Starts a menu icon as its click does.
fn start_menu(c: &mut Controller, code: &str) -> Result<(), String> {
    c.dispatch_menu_icon(code).map(|_| ()).map_err(|e| e.to_string())
}

/// Runs `code` with `points` and Enter until it ends; the objects it made.
fn make(c: &mut Controller, code: &str, points: &[[f64; 3]]) -> Result<Vec<om9_core::identity::ObjectId>, String> {
    let before: std::collections::BTreeSet<_> = c.document().entities.keys().copied().collect();
    start_menu(c, code).map_err(|e| format!("{code}: {e}"))?;
    let (_, _, stopped) = drive(c, points);
    if c.is_running() || c.addon_session().is_some() {
        c.cancel();
    }
    let made: Vec<_> = c.document().entities.keys().filter(|k| !before.contains(k)).copied().collect();
    if made.is_empty() {
        return Err(format!("{code} made nothing{}", stopped.map(|s| format!(" ({s})")).unwrap_or_default()));
    }
    Ok(made)
}

fn wavy(z: f64, y: f64) -> Vec<[f64; 3]> {
    (0..7).map(|i| [i as f64 * 3.0, y + 1.5 * (i as f64 * 0.9).sin(), z + 0.8 * (i as f64 * 0.7).cos()]).collect()
}

/// Builds a scene and selects it (Matrix way: objects first, then the command).
fn build_scene(c: &mut Controller, scene: Scene) -> Result<(), String> {
    use Scene::*;
    let interp = "CurveFreeFormInterpolatePoints";
    let rect = |c: &mut Controller, a: [f64; 3], b: [f64; 3]| make(c, "CurveRectangleCornertoCorner", &[a, b]);
    let loft = |c: &mut Controller, base: [f64; 3]| -> Result<Vec<om9_core::identity::ObjectId>, String> {
        let mut ids = Vec::new();
        for k in 0..3 {
            let pts: Vec<[f64; 3]> = wavy(base[2] + k as f64 * 0.5, base[1] + k as f64 * 4.0).into_iter().map(|p| [p[0] + base[0], p[1], p[2]]).collect();
            ids.extend(make(c, interp, &pts)?);
        }
        c.select_objects(&ids).map_err(|e| e.to_string())?;
        let made = make(c, "SurfaceLoft", &[])?;
        Ok(made)
    };
    let boxed = |c: &mut Controller, o: [f64; 3]| make(c, "SolidBoxCornertoCornerHeight", &[o, [o[0] + 10.0, o[1] + 8.0, o[2]], [o[0] + 10.0, o[1] + 8.0, o[2] + 6.0]]);
    let ids = match scene {
        Empty => return Ok(()),
        Curve => make(c, interp, &wavy(0.0, 0.0))?,
        Closed => rect(c, [0.0, 0.0, 0.0], [10.0, 6.0, 0.0])?,
        TwoCurves => {
            let mut v = make(c, interp, &wavy(0.0, 0.0))?;
            // Apart in Top, overlapping along X (Curve from 2 Views), standing up in Front.
            v.extend(make(c, interp, &[[0.0, 6.0, 1.0], [6.0, 6.0, 3.0], [12.0, 6.0, 2.0], [18.0, 6.0, 4.0]])?);
            v
        }
        Corner => {
            let mut v = make(c, "CurveLineSingleLine", &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]])?;
            v.extend(make(c, "CurveLineSingleLine", &[[10.0, 0.0, 0.0], [10.0, 8.0, 0.0]])?);
            v
        }
        TwoRails => {
            let mut v = make(c, interp, &[[0.0, 0.0, 0.0], [6.0, 1.0, 0.0], [12.0, -1.0, 0.0], [18.0, 0.0, 0.0]])?;
            v.extend(make(c, interp, &[[0.0, 6.0, 0.0], [6.0, 7.0, 0.0], [12.0, 5.0, 0.0], [18.0, 6.0, 0.0]])?);
            v.extend(make(c, "CurveArcStartEndDirection", &[[0.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 3.0, 3.0]])?);
            v
        }
        CrossingSurfaces => {
            let mut v = make(c, "SurfacePlaneCornertoCorner", &[[0.0, 0.0, 0.0], [10.0, 10.0, 0.0]])?;
            let a = make(c, "CurveLineSingleLine", &[[5.0, -2.0, -3.0], [5.0, 12.0, -3.0]])?;
            let b = make(c, "CurveLineSingleLine", &[[5.0, -2.0, 4.0], [5.0, 12.0, 4.0]])?;
            let both: Vec<_> = a.into_iter().chain(b).collect();
            c.select_objects(&both).map_err(|e| e.to_string())?;
            v.extend(make(c, "SurfaceLoft", &[])?);
            v
        }
        AdjacentSurfaces => {
            let mut v = make(c, "SurfacePlaneCornertoCorner", &[[0.0, 0.0, 0.0], [10.0, 10.0, 0.0]])?;
            v.extend(make(c, "SurfacePlaneCornertoCorner", &[[10.0, 0.0, 0.0], [20.0, 10.0, 0.0]])?);
            v
        }
        TwoClosed => {
            let mut v = rect(c, [0.0, 0.0, 0.0], [10.0, 6.0, 0.0])?;
            v.extend(rect(c, [5.0, 3.0, 0.0], [15.0, 9.0, 0.0])?);
            v
        }
        ThreeCurves => {
            let mut v = Vec::new();
            for k in 0..3 {
                v.extend(make(c, interp, &wavy(k as f64 * 0.5, k as f64 * 4.0))?);
            }
            v
        }
        Network => {
            let mut v = Vec::new();
            for pts in [
                [[0.0, 0.0, 0.0], [5.0, 0.0, 1.0], [10.0, 0.0, 0.0]],
                [[0.0, 8.0, 0.0], [5.0, 8.0, 1.0], [10.0, 8.0, 0.0]],
                [[0.0, 0.0, 0.0], [0.0, 4.0, 1.0], [0.0, 8.0, 0.0]],
                [[10.0, 0.0, 0.0], [10.0, 4.0, 1.0], [10.0, 8.0, 0.0]],
            ] {
                v.extend(make(c, interp, &pts)?);
            }
            v
        }
        RailProfile => {
            let mut v = make(c, interp, &[[0.0, 0.0, 0.0], [6.0, 2.0, 0.0], [12.0, -1.0, 0.0], [18.0, 1.0, 0.0]])?;
            v.extend(make(c, "CurveArcStartEndDirection", &[[0.0, -2.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 2.0]])?);
            v
        }
        Surface => loft(c, [0.0; 3])?,
        TwoSurfaces => {
            let mut v = make(c, "SurfacePlaneCornertoCorner", &[[0.0, 0.0, 0.0], [10.0, 10.0, 0.0]])?;
            v.extend(make(c, "SurfacePlaneCornertoCorner", &[[12.0, 0.0, 2.0], [22.0, 10.0, 2.0]])?);
            v
        }
        SurfaceCurve => {
            let mut v = loft(c, [0.0; 3])?;
            v.extend(make(c, interp, &[[2.0, 1.0, 6.0], [6.0, 4.0, 6.0], [10.0, 2.0, 6.0], [14.0, 5.0, 6.0]])?);
            v
        }
        Solid => boxed(c, [0.0; 3])?,
        Gem => make(c, "BuilderGemLoader", &[])?,
        ThreeGems => {
            let line = make(c, "CurveLineSingleLine", &[[0.0, 0.0, 0.0], [20.0, 0.0, 0.0]])?;
            c.select_objects(&line).map_err(|e| e.to_string())?;
            make(c, "BuilderGemOnCrv", &[])?
        }
        TwoSolids => {
            let mut v = boxed(c, [0.0; 3])?;
            v.extend(boxed(c, [5.0, 4.0, 3.0])?);
            v
        }
    };
    c.select_objects(&ids).map_err(|e| e.to_string())
}

fn polyline(points: &[[f64; 3]]) -> Vec<[f64; 3]> {
    points.to_vec()
}

/// The curve a curve-based command gets: the shape its own test uses.
fn curve_for(code: &str) -> Option<Vec<[f64; 3]>> {
    let tau = std::f64::consts::TAU;
    let pts: Vec<[f64; 3]> = match code {
        "TextOnCurve" | "Builder_Rope" | "BuilderMillWork" | "BuilderMillWorkC" => (0..12).map(|i| [i as f64 * 3.0 - 18.0, 4.0 * (i as f64 * 0.6).sin(), 0.0]).collect(),
        "BuilderFreeFormKnot" => (0..=64).map(|i| { let t = 0.3 + i as f64 / 64.0 * tau; [24.0 * t.sin(), 16.0 * (2.0 * t).sin(), 0.0] }).collect(),
        "BuilderNautilusBuilder" | "BuilderPatternBuilder" => (0..=24).map(|i| { let t = i as f64 / 24.0 * tau; [t.cos(), t.sin(), 0.0] }).collect(),
        "BuilderGallery" => (0..=48).map(|i| { let t = i as f64 / 48.0 * tau; [5.0 * t.cos(), 3.5 * t.sin(), 0.0] }).collect(),
        c if FROM_CURVE.contains(&c) => (0..8).map(|i| [i as f64 * 3.0, 2.0 * (i as f64 * 0.8).sin(), 0.0]).collect(),
        _ => return None,
    };
    Some(polyline(&pts))
}

fn scratch(host: &SharedHost, names: &[FeatureName<'_>]) -> Result<Controller, String> {
    let mut c = Controller::new(Document::with_template_tolerance("AutoCheckMenu"), crate::document_limits()).map_err(|e| e.to_string())?;
    c.attach_addons(host.clone(), names);
    Ok(c)
}

fn draw_curve(c: &mut Controller, pts: &[[f64; 3]]) -> Result<(), String> {
    let before: std::collections::BTreeSet<_> = c.document().entities.keys().copied().collect();
    c.submit("Polyline").map_err(|e| e.to_string())?;
    for p in pts {
        if c.session_typed_point(*p).is_err() {
            break;
        }
    }
    let _ = c.submit("");
    // The new curve (object ids are not in creation order).
    let id = *c.document().entities.keys().find(|k| !before.contains(k)).ok_or("no curve")?;
    c.select_objects(&[id]).map_err(|e| e.to_string())
}

/// A TSClay box cage (3 × 3 × 2) to edit; its id.
fn make_cage(c: &mut Controller) -> Result<om9_core::identity::ObjectId, String> {
    c.run_addon_command("TSClayBox").map_err(|e| e.to_string())?;
    c.accept_addon_builder().map_err(|e| e.to_string())?;
    if c.is_running() || c.addon_session().is_some() {
        c.cancel();
    }
    c.document()
        .entities
        .iter()
        .find(|(_, e)| om9_core::model::is_tspline_box_cage(e))
        .map(|(id, _)| *id)
        .ok_or_else(|| "no TSClay box".to_owned())
}

/// A TSClay plane cage (an open grid); its id.
fn make_plane(c: &mut Controller) -> Result<om9_core::identity::ObjectId, String> {
    let before: std::collections::BTreeSet<_> = c.document().entities.keys().copied().collect();
    c.run_addon_command("TSClayPlane").map_err(|e| e.to_string())?;
    c.accept_addon_builder().map_err(|e| e.to_string())?;
    if c.is_running() || c.addon_session().is_some() {
        c.cancel();
    }
    c.document().entities.keys().find(|k| !before.contains(k)).copied().ok_or_else(|| "no TSClay plane".to_owned())
}

/// Drives a started command to its end: the panel's Enter, points, Enter for a selection.
/// Returns (preview ms, finish ms, what stopped it if it did not finish).
fn drive(c: &mut Controller, points: &[[f64; 3]]) -> (f64, f64, Option<String>) {
    use om9_addon_abi::session::Want;
    let mut preview_ms = 0.0;
    let mut finish_ms = 0.0;
    let mut used = 0;
    let mut used_before = usize::MAX;
    let mut last_prompt = String::new();
    let mut same = 0;
    for _ in 0..12 {
        if c.addon_session().is_some_and(|s| s.reply.state["awaiting_start"] == true)
            && let Err(e) = c.start_ring_preview() {
            return (preview_ms, finish_ms, Some(e.to_string()));
        }
        if let Some(b) = c.addon_builder() {
            // Preview time = what a value change costs (dragging a value): the first
            // dimension moved by one step, then the preview redrawn.
            let nudge = b.specs.iter().find_map(|spec| {
                // Zero is the automatic value for profile overrides. A 0.01 mm
                // override collapses the Jump Ring rail instead of testing its default.
                if !b.active(spec) { return None; }
                let v = b.values.get(&spec.key)?;
                match (&spec.kind, v) {
                    (om9_addons::settings::Kind::Float { max, step, .. }, om9_addons::settings::SettingValue::Float(x)) if *x != 0.0 => {
                        let st = step.unwrap_or(0.1);
                        let next = if max.is_some_and(|m| x + st > m) { x - st } else { x + st };
                        Some((spec.key.clone(), om9_addons::settings::SettingValue::Float(next)))
                    }
                    _ => None,
                }
            });
            let t = Instant::now();
            if preview_ms == 0.0 && let Some((key, value)) = nudge {
                if let Err(e) = c.set_builder_value(&key, value) {
                    return (preview_ms, finish_ms, Some(e.to_string()));
                }
            }
            if c.addon_builder().is_some_and(|b| b.code == "BuilderRaised") {
                for update in ["UpdateText", "UpdateRing"] {
                    if let Err(e) = c.submit(update) {
                        return (preview_ms, finish_ms, Some(e.to_string()));
                    }
                }
            }
            c.refresh_builder_preview();
            preview_ms += t.elapsed().as_secs_f64() * 1000.0;
            let error = c.addon_builder().and_then(|b| b.preview.error.clone());
            let t = Instant::now();
            let accepted = c.accept_addon_builder();
            finish_ms += t.elapsed().as_secs_f64() * 1000.0;
            if let Err(e) = accepted {
                return (preview_ms, finish_ms, Some(error.unwrap_or_else(|| e.to_string())));
            }
            continue;
        }
        if !c.is_running() && c.addon_session().is_none() {
            return (preview_ms, finish_ms, None);
        }
        let prompt = c.prompt_text();
        // The same prompt again after a point is progress (Next point …), not a stall.
        if prompt == last_prompt && used == used_before {
            same += 1;
            if same >= 2 {
                return (preview_ms, finish_ms, Some(format!("dừng ở: {}", prompt.trim())));
            }
        } else {
            same = 0;
            last_prompt = prompt;
        }
        let want = c.addon_session().map(|s| s.reply.want);
        used_before = used;
        let t = Instant::now();
        let step = match want {
            // One more place is only an offer: the command has what it needs.
            Some(Want::Point) if c.prompt_text().contains("Pick another") => c.submit("").map(|_| ()),
            Some(Want::Point) if used < points.len() => {
                used += 1;
                c.session_typed_point(points[used - 1])
            }
            // A number: Enter keeps the command's default (a click gives a distance, which is
            // no valid position or weight); a click (a radius from the center) only if the
            // default is refused.
            Some(Want::Number) => match c.submit("") {
                Err(_) if used < points.len() => {
                    used += 1;
                    c.session_typed_point(points[used - 1])
                }
                other => other.map(|_| ()),
            },
            // An app command (not an add-on) that asks for a point: typed coordinates, as a
            // user types them; Enter once the points run out or one is refused.
            None if used < points.len() && wants_point(&c.prompt_text()) => {
                used += 1;
                let p = points[used - 1];
                c.submit(&format!("{},{},{}", p[0], p[1], p[2])).or_else(|_| c.submit(""))
            }
            // Prong or Bead on Surface: Enter without a point is refused, so give the middle.
            _ => c.submit("").or_else(|error| match error {
                om9_core::Error::Missing("click on the selected surface") => c.submit("UV=0.5,0.5"),
                error => Err(error),
            }),
        };
        finish_ms += t.elapsed().as_secs_f64() * 1000.0;
        if let Err(e) = step {
            return (preview_ms, finish_ms, Some(e.to_string()));
        }
    }
    (preview_ms, finish_ms, Some(format!("chưa xong sau 12 bước: {}", c.prompt_text().trim())))
}

/// Whether an app command's prompt asks for a point (Rhino wording).
fn wants_point(prompt: &str) -> bool {
    let p = prompt.to_lowercase();
    ["point", "corner", "center", "start", "end", "radius", "height", "location", "base of", "đáy", "điểm", "góc", "tâm", "bán kính", "chiều cao"]
            .iter()
            .any(|w| p.contains(w))
}

fn waiting_for_input(reason: &str) -> bool {
    let lower = reason.to_lowercase();
    ["select ", "pick ", "chọn ", "bấm ", "nothing is selected", "needs two openings",
     "start of the axis", "no creases there", "không có cạnh sắc", "dừng ở:"]
        .iter().any(|word| lower.contains(word))
}

#[cfg(test)]
#[test]
fn geometry_refusal_is_not_a_selection_prompt() {
    assert!(!waiting_for_input("Jump Ring Builder: wire thickness is too large for the tightest ring bend"));
    assert!(waiting_for_input("I/O: TSClay from Surface: nothing is selected"));
}

/// Saves the drawing as Save does, opens the file again and compares every object.
/// The memory limits are the window's own, so a refusal here is one the user would meet.
pub fn save_and_reopen(c: &Controller) -> Result<(), String> {
    use om9_core::{geometry::Geometry, model::Entity};
    let path = std::env::temp_dir().join(format!("om9-check-{}.om9", uuid::Uuid::new_v4()));
    let opened = c.save_archive_for_batch(&path).map_err(|e| format!("lưu: {e}"))
        .and_then(|()| Controller::open_archive_for_batch(&path, crate::document_limits()).map_err(|e| format!("mở lại: {e}")));
    let _ = std::fs::remove_file(&path);
    let opened = opened?;
    let same = |a: &Entity, b: &Entity| a.placement == b.placement && a.label == b.label && a.attributes == b.attributes
        && match (&a.geometry, &b.geometry) {
            (Geometry::Brep(a), Geometry::Brep(b)) => a.canonical_fingerprints() == b.canonical_fingerprints(),
            (a, b) => a == b,
        };
    let (before, after) = (&c.document().entities, &opened.document().entities);
    if before.len() != after.len() || before.iter().any(|(id, a)| after.get(id).is_none_or(|b| !same(a, b))) {
        return Err("mở lại thấy khác".into());
    }
    Ok(())
}

/// Commands whose result is also written as an STL: rings, cutters, a channel and TSClay objects.
const STL_CHECK: &[&str] = &[
    "BuilderKnot", "BuilderEternity", "BuilderSignet", "BuilderRaised", "BuilderGallery", "BuilderGemCutter",
    "BuilderChannelBuilder", "TSClayRing", "TSClaySphere", "TSClaySignetRing", "SolidTorus",
];

/// Exports the solids and meshes made since `before` as File > Export STL does.
fn export_new_stl(c: &mut Controller, before: &Document) -> Result<String, String> {
    use om9_core::geometry::Geometry;
    let made: Vec<_> = c.document().entities.iter()
        .filter(|(id, e)| !before.entities.contains_key(id) && matches!(e.geometry, Geometry::Brep(_) | Geometry::Mesh(_)))
        .map(|(id, _)| *id).collect();
    c.clear_selection();
    c.select_objects(&made).map_err(|e| e.to_string())?;
    let path = std::env::temp_dir().join(format!("om9-check-{}.stl", uuid::Uuid::new_v4()));
    let report = c.export_stl_selected(&path).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&path);
    let report = report?;
    let state = if report.watertight() { "kín".to_owned() } else { format!("{} cạnh hở", report.open_edges) };
    Ok(format!(", STL {} tam giác, {state}", report.triangles))
}

/// One attempt at a command in a fresh scratch document prepared by `prepare`.
fn attempt(
    host: &SharedHost,
    names: &[FeatureName<'_>],
    group: &'static str,
    code: &str,
    prepare: &dyn Fn(&mut Controller) -> Result<(), String>,
) -> CheckRow {
    attempt_steps(host, names, group, code, &|c| prepare(c).map(|()| Vec::new()))
}

/// What a user does once a command runs, before the general answers of [`drive`].
enum Step {
    /// A click on an object at a point.
    Click(om9_core::identity::ObjectId, [f64; 3]),
    Type(&'static str),
}

fn act(c: &mut Controller, steps: &[Step]) -> Result<(), String> {
    for step in steps {
        match step {
            Step::Click(id, at) => {
                c.note_session_pick(Some(*at));
                c.select_root(Some(*id), c.addon_collects_objects()).map_err(|e| e.to_string())?;
                c.refresh_addon_session();
            }
            Step::Type(text) => { c.submit(text).map_err(|e| format!("{text}: {e}"))?; }
        }
    }
    Ok(())
}

/// The commands of [`click_steps`].
const CLICKED: [&str; 11] = ["TransformArrayAlongCurve", "TransformSmartPattern", "TransformOrientPerpendiculartoCurve",
    "TransformArrayAlongSurface", "TransformSplop", "TransformFlowAlongCurve", "TransformFlowAlongSurface", "gvSmartFlow", "gvSmartFlowPullDownCurves",
    "SolidSphereTangenttoCurves", "OthersCuttoFingerRail"];

/// Commands that ask for their objects one after the other, as the original does: the drawing
/// with the first of them selected, and the clicks that follow.
fn click_steps(c: &mut Controller, code: &str) -> Result<Vec<Step>, String> {
    use Step::{Click, Type};
    let block = |c: &mut Controller, o: [f64; 3]| make(c, "SolidBoxCornertoCornerHeight", &[o, [o[0] + 2.0, o[1] + 2.0, o[2]], [o[0] + 2.0, o[1] + 2.0, o[2] + 1.0]]);
    let sheet = |c: &mut Controller, x: f64, z: f64| make(c, "SurfacePlaneCornertoCorner", &[[x, 0.0, z], [x + 10.0, 10.0, z]]).map(|v| v[0]);
    let pick = |c: &mut Controller, ids: &[om9_core::identity::ObjectId]| c.select_objects(ids).map_err(|e| e.to_string());
    let linked = |c: &mut Controller| -> Result<om9_core::identity::ObjectId, String> {
        let (base, over) = (sheet(c, 0.0, 0.0)?, sheet(c, 20.0, 3.0)?);
        pick(c, &[])?;
        start_menu(c, "gvSmartFlow")?;
        act(c, &[Click(base, [0.1, 0.1, 0.0]), Click(over, [20.1, 0.1, 3.0])])?;
        match drive(c, &[]).2 { None => Ok(over), Some(why) => Err(why) }
    };
    Ok(match code {
        "TransformArrayAlongCurve" | "TransformSmartPattern" | "TransformOrientPerpendiculartoCurve" => {
            let path = make(c, "CurveFreeFormInterpolatePoints", &wavy(0.0, 6.0))?[0];
            let object = block(c, [0.0; 3])?;
            pick(c, &object)?;
            let steps = vec![Click(path, wavy(0.0, 6.0)[0])];
            if code == "TransformOrientPerpendiculartoCurve" { [Type("1,1,0")].into_iter().chain(steps).collect() } else { steps }
        }
        "TransformArrayAlongSurface" | "TransformSplop" => {
            let over = sheet(c, 20.0, 3.0)?;
            let object = block(c, [0.0; 3])?;
            pick(c, &object)?;
            let first = if code == "TransformSplop" { vec![Type("1,1,0"), Type("3,1,0")] } else { vec![Type("1,1,0"), Type("0,0,1")] };
            let last = (code == "TransformSplop").then_some(Type("25,5,3"));
            first.into_iter().chain([Click(over, [21.0, 1.0, 3.0])]).chain(last).collect()
        }
        "TransformFlowAlongSurface" => {
            let (base, over) = (sheet(c, 0.0, 0.0)?, sheet(c, 20.0, 3.0)?);
            let object = block(c, [2.0, 2.0, 0.0])?;
            pick(c, &object)?;
            vec![Click(base, [0.1, 0.1, 0.0]), Click(over, [20.1, 0.1, 3.0])]
        }
        "TransformFlowAlongCurve" => {
            let line = make(c, "CurveLineSingleLine", &[[0.0, 0.0, 0.0], [6.0, 0.0, 0.0]])?[0];
            let path = make(c, "CurveFreeFormInterpolatePoints", &wavy(20.0, 6.0))?[0];
            let object = block(c, [2.0, 0.0, 0.0])?;
            pick(c, &object)?;
            vec![Click(line, [0.1, 0.0, 0.0]), Click(path, wavy(20.0, 6.0)[0])]
        }
        "gvSmartFlow" => {
            let (base, over) = (sheet(c, 0.0, 0.0)?, sheet(c, 20.0, 3.0)?);
            pick(c, &[])?;
            vec![Click(base, [0.1, 0.1, 0.0]), Click(over, [20.1, 0.1, 3.0])]
        }
        "gvSmartFlowPullDownCurves" => {
            let over = linked(c)?;
            let line = make(c, "CurveLineSingleLine", &[[22.0, 2.0, 3.0], [28.0, 7.0, 3.0]])?;
            pick(c, &[])?;
            vec![Click(over, [21.0, 8.0, 3.0]), Click(line[0], [25.0, 4.5, 3.0]), Type("")]
        }
        "SolidSphereTangenttoCurves" => {
            let a = make(c, "CurveLineSingleLine", &[[0.0, 0.0, 0.0], [20.0, 0.0, 0.0]])?[0];
            let b = make(c, "CurveLineSingleLine", &[[0.0, 0.0, 0.0], [0.0, 20.0, 0.0]])?[0];
            pick(c, &[])?;
            vec![Click(a, [4.0, 0.0, 0.0]), Click(b, [0.0, 4.0, 0.0]), Type("4"), Type("4,4,0")]
        }
        "OthersCuttoFingerRail" => {
            make(c, "BuilderRingRail", &[])?;
            let object = make(c, "SolidBoxCornertoCornerHeight", &[[-4.0, -4.0, 6.0], [4.0, 4.0, 6.0], [4.0, 4.0, 12.0]])?;
            pick(c, &object)?;
            Vec::new()
        }
        _ => return Err("no clicks written for this command".into()),
    })
}

fn attempt_steps(
    host: &SharedHost,
    names: &[FeatureName<'_>],
    group: &'static str,
    code: &str,
    prepare: &dyn Fn(&mut Controller) -> Result<Vec<Step>, String>,
) -> CheckRow {
    let mut row = CheckRow {
        group,
        code: code.to_owned(),
        outcome: Outcome::Fail,
        detail: String::new(),
        start_ms: 0.0,
        preview_ms: 0.0,
        finish_ms: 0.0,
        new_objects: 0,
        save_error: None,
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(CheckRow, Controller), String> {
        let mut c = scratch(host, names)?;
        let steps = prepare(&mut c)?;
        let before = c.document().clone();
        let before_parts = c.subselection().len();
        let before_rev = c.sub_revision();
        let mut row = row.clone();
        let t = Instant::now();
        // Curve, Surface and Solid commands start as their menu icon does (some, as Box
        // Diagonal or Sphere 3 Points, are a mode of one command and have no typed name).
        let started = if !matches!(group, "Builder" | "TSClay") {
            start_menu(&mut c, code)
        } else {
            c.submit(code).map(|_| ()).map_err(|e| e.to_string())
        };
        row.start_ms = t.elapsed().as_secs_f64() * 1000.0;
        if let Err(e) = started {
            row.detail = e.to_string();
            // A refusal that asks for a pick is a command waiting for input, not a fault.
            if waiting_for_input(&row.detail) {
                row.outcome = Outcome::NeedsInput;
            }
            return Ok((row, c));
        }
        let pts: &[[f64; 3]] = if !matches!(group, "Builder" | "TSClay") { &DRAW_POINTS } else { &BUILDER_POINTS };
        let (preview, finish, stopped) = match act(&mut c, &steps) {
            Ok(()) => drive(&mut c, pts),
            Err(why) => (0.0, 0.0, Some(why)),
        };
        row.preview_ms = preview;
        row.finish_ms = finish;
        row.new_objects = c.document().entities.keys().filter(|id| !before.entities.contains_key(id)).count();
        let changed = c.document() != &before;
        let picked = c.sub_revision() != before_rev || c.subselection().len() != before_parts;
        match stopped {
            None if changed || picked => {
                row.outcome = Outcome::Pass;
                row.detail = if row.new_objects > 0 { format!("tạo {} vật", row.new_objects) } else if changed { "đã sửa vật".into() } else { "đã đổi vùng chọn".into() };
            }
            None if STATE_ONLY.contains(&code) => {
                // These set a mode, a plane or a saved selection: nothing in the model changes.
                row.outcome = Outcome::Pass;
                row.detail = "chạy xong (lệnh đặt chế độ / mặt phẳng / bộ chọn, không đổi vật)".into();
            }
            None => {
                row.outcome = Outcome::NeedsInput;
                row.detail = "chạy xong nhưng không thay đổi gì".into();
            }
            Some(why) => {
                // Never count a refused or partially committed operation as successful.
                row.outcome = if !changed && waiting_for_input(&why) {
                    Outcome::NeedsInput
                } else {
                    Outcome::Fail
                };
                row.detail = why;
            }
        }
        if c.is_running() || c.addon_session().is_some() {
            c.cancel();
        }
        // Whatever a command leaves in the drawing has to survive Save and Open.
        if changed && let Err(why) = save_and_reopen(&c) {
            row.outcome = Outcome::Fail;
            row.detail = format!("KHÔNG LƯU ĐƯỢC: {why}");
            row.save_error = Some(why);
        } else if row.new_objects > 0 && STL_CHECK.contains(&code) {
            match export_new_stl(&mut c, &before) {
                Ok(note) => row.detail.push_str(&note),
                Err(why) => {
                    row.outcome = Outcome::Fail;
                    row.detail = format!("KHÔNG XUẤT ĐƯỢC STL: {why}");
                    row.save_error = Some(why);
                }
            }
        }
        Ok((row, c))
    }));
    match result {
        Ok(Ok((r, _))) => r,
        Ok(Err(e)) => {
            row.detail = format!("không chuẩn bị được: {e}");
            row
        }
        Err(panic) => {
            row.detail = format!(
                "sập (panic): {}",
                panic.downcast_ref::<&str>().map(|s| (*s).to_owned()).or_else(|| panic.downcast_ref::<String>().cloned()).unwrap_or_default()
            );
            row
        }
    }
}

/// Runs one command with the inputs it may need; cage edits try a face, an edge, then the
/// whole cage, and keep the first attempt that passes.
pub fn check_command(host: &SharedHost, names: &[FeatureName<'_>], group: &'static str, code: &str) -> CheckRow {
    if CLICKED.contains(&code) {
        return attempt_steps(host, names, group, code, &|c| click_steps(c, code));
    }
    if matches!(group, "Curve" | "Surface" | "Solid") {
        let scene = scene_for(code);
        let mut row = attempt(host, names, group, code, &move |c| {
            build_scene(c, scene)?;
            // Dup Edge works on clicked edges: give it the first one.
            if code == "CurveCurveFromObjectsDuplicateEdge" {
                let (id, edge) = c.document().entities.iter().find_map(|(id, entity)| match &entity.geometry {
                    om9_core::geometry::Geometry::Brep(shape) => Some((*id, *shape.topology().edges.iter().next()?)),
                    _ => None,
                }).ok_or("no solid edge")?;
                c.toggle_subobject(id, om9_scene::scene::Subelement::BrepEdge(edge)).map_err(|e| e.to_string())?;
            }
            Ok(())
        });
        if scene != Scene::Empty {
            row.detail = format!("{} [{scene:?}]", row.detail);
        }
        return row;
    }
    // These menus work on whatever is selected: gems, solids, curves or surfaces. The first
    // selection the command accepts is the one it is checked with.
    if matches!(group, "Transform" | "Tools" | "Gem" | "Setting" | "Cutter") {
        use Scene::*;
        let scenes: &[Scene] = if matches!(group, "Transform" | "Tools") {
            &[Solid, Closed, Curve, SurfaceCurve, TwoSolids, TwoCurves, Gem, Empty]
        } else { &[Gem, ThreeGems, Empty, Curve, Closed, TwoCurves, Surface, Solid] };
        let mut best: Option<CheckRow> = None;
        for &scene in scenes {
            let mut row = attempt(host, names, group, code, &move |c| build_scene(c, scene));
            row.detail = format!("{} [{scene:?}]", row.detail);
            if row.outcome == Outcome::Pass || row.save_error.is_some() { return row; }
            if best.as_ref().is_none_or(|b| b.outcome == Outcome::NeedsInput && row.outcome == Outcome::Fail && row.new_objects > 0) { best = Some(row); }
        }
        return best.expect("scenes");
    }
    if let Some(&(_, n)) = FROM_CURVES.iter().find(|(c, _)| *c == code) {
        return attempt(host, names, group, code, &move |c| {
            let mut ids = Vec::new();
            for k in 0..n {
                // Sweeps: the first curve is the rail along X, the last a profile across it.
                let pts: Vec<[f64; 3]> = if code.starts_with("TSClaySweep") && k == n - 1 {
                    (0..7).map(|i| { let t = i as f64 / 6.0 * std::f64::consts::PI; [0.0, 2.0 * t.cos(), 2.0 * t.sin()] }).collect()
                } else {
                    (0..8).map(|i| [i as f64 * 3.0, k as f64 * 5.0 + 0.6 * (i as f64).sin(), k as f64 * 1.5]).collect()
                };
                draw_curve(c, &pts)?;
                ids.extend(c.selected().iter().copied());
            }
            c.select_objects(&ids).map_err(|e| e.to_string())
        });
    }
    if code == "TSClayRemoveCreases" {
        return attempt(host, names, group, code, &|c| {
            let id = make_cage(c)?;
            let om9_core::geometry::Geometry::Mesh(mesh) = &c.document().entities[&id].geometry else {
                return Err("missing cage".into());
            };
            let [a, b] = [mesh.faces[0][0], mesh.faces[0][1]];
            c.select_objects(&[id]).map_err(|e| e.to_string())?;
            c.select_subobject(id, Subelement::MeshEdge { a: a.min(b), b: a.max(b) }).map_err(|e| e.to_string())?;
            c.submit("TSClayCrease").map_err(|e| e.to_string())?;
            c.refresh_addon_session();
            Ok(())
        });
    }
    if matches!(code, "TSClayFromMesh" | "TSClayFromTSplines" | "TSClayWrap") {
        return attempt(host, names, group, code, &|c| {
            let id = make_cage(c)?;
            let mut ids = vec![id];
            if code == "TSClayWrap" {
                c.select_objects(&[]).map_err(|e| e.to_string())?;
                ids.push(make_plane(c)?);
            }
            c.select_objects(&ids).map_err(|e| e.to_string())
        });
    }
    if code == "TSClayFromSurface" {
        return attempt(host, names, group, code, &|c| {
            let id = make_plane(c)?;
            c.select_objects(&[id]).map_err(|e| e.to_string())?;
            c.submit("TSClayToNurbs").map_err(|e| e.to_string())?;
            if let Some(reason) = drive(c, &[]).2 { return Err(reason); }
            let surface = c.document().entities.iter().find_map(|(id, entity)| {
                matches!(entity.geometry, om9_core::geometry::Geometry::Surface(_)).then_some(*id)
            }).ok_or("TSClayToNurbs did not create a surface")?;
            c.select_objects(&[surface]).map_err(|e| e.to_string())
        });
    }
    if CAGE_AND_CURVE.contains(&code) {
        return attempt(host, names, group, code, &|c| {
            // Match fits an open border to the curve: a TSClay plane has one.
            let id = if code == "TSClayMatch" { make_plane(c)? } else { make_cage(c)? };
            draw_curve(c, &[[0.0, 0.0, 3.0], [4.0, 1.0, 6.0], [8.0, -1.0, 9.0], [12.0, 0.0, 12.0]])?;
            let curve = *c.selected().first().ok_or("curve")?;
            c.select_objects(&[id, curve]).map_err(|e| e.to_string())?;
            if code == "TSClayExtrudeAlongCurve" {
                c.toggle_subobject(id, om9_scene::scene::Subelement::MeshFace(0)).map_err(|e| e.to_string())?;
            }
            Ok(())
        });
    }
    if matches!(code, "TSClayRebuild" | "TSClayToNurbs") {
        // Both work on a cage that is one open grid: a TSClay plane.
        return attempt(host, names, group, code, &|c| {
            let id = make_plane(c)?;
            c.select_objects(&[id]).map_err(|e| e.to_string())
        });
    }
    if let Some(pts) = curve_for(code) {
        return attempt(host, names, group, code, &move |c| draw_curve(c, &pts));
    }
    if group == "Builder" || PRIMITIVES.contains(&code) {
        return attempt(host, names, group, code, &|_| Ok(()));
    }
    use om9_scene::scene::Subelement;
    let picks: [(&str, fn(&om9_core::geometry::Mesh) -> Option<Subelement>); 3] = [
        ("mặt", |m| (!m.faces.is_empty()).then_some(Subelement::MeshFace(0))),
        ("cạnh", |m| m.faces.first().map(|f| Subelement::MeshEdge { a: f[0].min(f[1]), b: f[0].max(f[1]) })),
        ("cả lồng", |_| None),
    ];
    let mut first: Option<CheckRow> = None;
    for (label, pick) in picks {
        let mut row = attempt(host, names, group, code, &|c| {
            let id = make_cage(c)?;
            c.select_objects(&[id]).map_err(|e| e.to_string())?;
            let om9_core::geometry::Geometry::Mesh(mesh) = &c.document().entities[&id].geometry else {
                return Err("cage".into());
            };
            if let Some(part) = pick(mesh) {
                c.toggle_subobject(id, part).map_err(|e| e.to_string())?;
            }
            Ok(())
        });
        if row.outcome == Outcome::Pass {
            row.detail = format!("{} (chọn {label})", row.detail);
            return row;
        }
        if first.is_none() {
            first = Some(row);
        }
    }
    first.expect("three attempts")
}

/// Runs the whole check.
pub fn run(host: &SharedHost, names: &[FeatureName<'_>], progress: impl FnMut(usize, usize, &str)) -> Vec<CheckRow> {
    run_until(host, names, progress, &std::sync::atomic::AtomicBool::new(false))
}

/// [`run`], stopping before the next command once `stop` is set (the window's Cancel).
pub fn run_until(
    host: &SharedHost,
    names: &[FeatureName<'_>],
    mut progress: impl FnMut(usize, usize, &str),
    stop: &std::sync::atomic::AtomicBool,
) -> Vec<CheckRow> {
    let mut codes = menu_codes(host);
    // OM9_AUTOCHECK_ONLY=TSClayPipe,BuilderKnot: just those.
    if let Ok(only) = std::env::var("OM9_AUTOCHECK_ONLY") {
        let only: Vec<&str> = only.split(',').map(str::trim).collect();
        codes.retain(|(_, c)| only.contains(&c.as_str()));
    }
    let total = codes.len();
    let mut rows = Vec::with_capacity(total);
    for (i, (group, code)) in codes.iter().enumerate() {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        progress(i, total, code);
        rows.push(check_command(host, names, group, code));
    }
    progress(rows.len(), total, "");
    rows
}

/// The report as a Markdown table, in Vietnamese.
pub fn report_markdown(rows: &[CheckRow]) -> String {
    let pass = rows.iter().filter(|r| r.outcome == Outcome::Pass).count();
    let needs = rows.iter().filter(|r| r.outcome == Outcome::NeedsInput).count();
    let fail = rows.iter().filter(|r| r.outcome == Outcome::Fail).count();
    let slow = rows.iter().filter(|r| r.slow()).count();
    let mut out = format!(
        "# AutoCheckMenu – OM9 {}\n\n{} lệnh: {pass} đạt, {needs} cần thêm thao tác, {fail} lỗi, {slow} chậm (> 1,5 s một bước).\n\n| # | Menu | Lệnh | Kết quả | Khởi động ms | Preview ms | Enter ms | Ghi chú |\n|---|---|---|---|---:|---:|---:|---|\n",
        env!("CARGO_PKG_VERSION"),
        rows.len()
    );
    for (i, r) in rows.iter().enumerate() {
        let outcome = match (&r.outcome, r.slow()) {
            (Outcome::Pass, false) => "Đạt",
            (Outcome::Pass, true) => "Đạt (chậm)",
            (Outcome::NeedsInput, _) => "Cần thêm thao tác",
            (Outcome::Fail, _) => "LỖI",
        };
        out.push_str(&format!(
            "| {} | {} | {} | {} | {:.0} | {:.0} | {:.0} | {} |\n",
            i + 1,
            r.group,
            r.code,
            outcome,
            r.start_ms,
            r.preview_ms,
            r.finish_ms,
            r.detail.replace('|', "/").replace('\n', " ")
        ));
    }
    out
}
