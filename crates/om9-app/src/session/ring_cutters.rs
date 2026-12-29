// SPDX-License-Identifier: LGPL-2.1-or-later
//! Host sessions for the remaining M07 Cutter commands:
//! - `OthersCuttoFingerRail` (`gvCutRingRail`)
//! - `BuilderPlaneandCubeCutters` (`gvPlaneAndCubeCutters`)
//! - `BuilderQuadFlip` (`gvQuadFlip`)
//! - `BuilderBooleanBuilder` (`gvBooleanBuilder`)
//!
//! No command mutates geometry outside host transactions (`commit_utility_mutations`).

use super::{
    Controller, Error, Result,
    gem_cutters::{CUTTER_CUT_SLOT, CUTTER_PAYLOAD_VERSION},
    measure::{MeasureUnit, Measurement},
};
use om9_core::{
    cutters::{
        boolean_builder::{
            AutoAdjust, BooleanBuilderOp, BooleanBuilderParams, BooleanBuilderResult,
            SolidCheckReport, check_solid, execute as execute_boolean_builder,
        },
        finger_rail::{
            FingerRailCutResult, FingerRailCutterParams, build_finger_cylinder_from_circle,
            build_finger_cylinder_from_curve, cut_targets_with_cylinder,
        },
        invert_transform, place as place_mesh,
        plane_cube::{
            CutterQuad, PlaneCubeBody, PlaneCubeKind, PlaneCubeParams, build_boolean_cutter_solid,
            build_plane_cube,
        },
        quad_flip::{QuadFlipParams, QuadFlipResult, quad_flip_mesh},
    },
    geometry::{Geometry, Mesh, Point3, Transform},
    identity::ObjectId,
    mesh_csg::{BooleanOp, CsgOptions, mesh_boolean},
    model::{CUTTER_EXTENSION_SLOT, Entity, Extension},
    transaction::Mutation,
};

/// `OthersCuttoFingerRail` (`gvCutRingRail`) catalog command key.
pub const CUT_TO_FINGER_RAIL: &str = "OthersCuttoFingerRail";
/// `BuilderPlaneandCubeCutters` (`gvPlaneAndCubeCutters`) catalog command key.
pub const PLANE_AND_CUBE: &str = "BuilderPlaneandCubeCutters";
/// `BuilderQuadFlip` (`gvQuadFlip`) catalog command key.
pub const QUAD_FLIP: &str = "BuilderQuadFlip";
/// `BuilderBooleanBuilder` (`gvBooleanBuilder`) catalog command key.
pub const BOOLEAN_BUILDER: &str = "BuilderBooleanBuilder";

/// Which of the four ring/utility cutter builders owns the active session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum RingCutterTool {
    CutToFingerRail,
    PlaneAndCube,
    QuadFlip,
    BooleanBuilder,
}

impl RingCutterTool {
    pub const ALL: [(&'static str, Self); 4] = [
        (CUT_TO_FINGER_RAIL, Self::CutToFingerRail),
        (PLANE_AND_CUBE, Self::PlaneAndCube),
        (QUAD_FLIP, Self::QuadFlip),
        (BOOLEAN_BUILDER, Self::BooleanBuilder),
    ];

    pub fn feature(self) -> &'static str {
        match self {
            Self::CutToFingerRail => CUT_TO_FINGER_RAIL,
            Self::PlaneAndCube => PLANE_AND_CUBE,
            Self::QuadFlip => QUAD_FLIP,
            Self::BooleanBuilder => BOOLEAN_BUILDER,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CutToFingerRail => "Cut to Finger Rail",
            Self::PlaneAndCube => "Plane & Cube Cutters",
            Self::QuadFlip => "Quad Flip",
            Self::BooleanBuilder => "Boolean Builder",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::CutToFingerRail => "cut_to_finger_rail",
            Self::PlaneAndCube => "plane_and_cube_cutters",
            Self::QuadFlip => "quad_flip",
            Self::BooleanBuilder => "boolean_builder",
        }
    }

    pub fn transaction_label(self) -> &'static str {
        match self {
            Self::CutToFingerRail => "Cut to Finger Rail",
            Self::PlaneAndCube => "Plane & Cube Cutter",
            Self::QuadFlip => "Quad Flip",
            Self::BooleanBuilder => "Boolean Builder",
        }
    }

    pub fn from_feature(feature: &str) -> Option<Self> {
        if let Some((_, tool)) = Self::ALL.into_iter().find(|(id, _)| *id == feature) {
            return Some(tool);
        }
        match feature {
            "OM9-CUTTER-008" => Some(Self::CutToFingerRail),
            "OM9-TOOLS-041" => Some(Self::BooleanBuilder),
            _ => None,
        }
    }

    pub fn handles(feature: &str) -> bool {
        Self::from_feature(feature).is_some()
    }

    /// Typed CLI aliases (case-insensitive, optional leading `_`).
    pub fn command_name(text: &str) -> Option<&'static str> {
        let key = text
            .trim()
            .trim_start_matches('_')
            .to_ascii_lowercase()
            .replace([' ', '-', '_'], "");
        match key.as_str() {
            "otherscuttofingerrail" | "gvcutringrail" | "cuttofingerrail" | "cutringrail"
            | "om9cutter008" => Some(CUT_TO_FINGER_RAIL),
            "builderplaneandcubecutters"
            | "gvplaneandcubecutters"
            | "planeandcubecutters"
            | "planecubecutters"
            | "planeandcube" => Some(PLANE_AND_CUBE),
            "builderquadflip" | "gvquadflip" | "quadflip" => Some(QUAD_FLIP),
            "builderbooleanbuilder" | "gvbooleanbuilder" | "booleanbuilder" | "om9tools041" => {
                Some(BOOLEAN_BUILDER)
            }
            _ => None,
        }
    }
}

/// Active viewport pick target inside `RingCutterSession`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RingCutterPickMode {
    #[default]
    None,
    FingerRailCurve,
    FingerRailTarget,
    PlaneCubeTarget,
    QuadFlipSource,
    BooleanObj1,
    BooleanObj2,
}

#[derive(Debug, Clone)]
pub struct FingerRailState {
    pub params: FingerRailCutterParams,
    pub rail_curve_id: Option<ObjectId>,
    pub rail_label: String,
    pub using_ring_rail: bool,
    pub radius_mm: Option<f64>,
    pub rail_center: Point3,
    pub rail_normal: Point3,
    pub rail_x_axis: Point3,
    pub rail_points: Vec<Point3>,
    pub targets: Vec<ObjectId>,
    pub cylinder_mesh: Option<Mesh>,
    pub cut_result: Option<FingerRailCutResult>,
}

impl Default for FingerRailState {
    fn default() -> Self {
        Self {
            params: FingerRailCutterParams::default(),
            rail_curve_id: None,
            rail_label: "None".to_owned(),
            using_ring_rail: false,
            radius_mm: None,
            rail_center: [0.0; 3],
            rail_normal: [0.0, 1.0, 0.0],
            rail_x_axis: [1.0, 0.0, 0.0],
            rail_points: Vec::new(),
            targets: Vec::new(),
            cylinder_mesh: None,
            cut_result: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlaneCubeState {
    pub params: PlaneCubeParams,
    pub boolean_cut: bool,
    pub keep_cutter: bool,
    pub targets: Vec<ObjectId>,
    pub body: Option<PlaneCubeBody>,
    pub cut_results: Vec<(ObjectId, Mesh)>,
}

impl Default for PlaneCubeState {
    fn default() -> Self {
        Self {
            params: PlaneCubeParams::default(),
            boolean_cut: false,
            keep_cutter: true,
            targets: Vec::new(),
            body: None,
            cut_results: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct QuadFlipState {
    pub params: QuadFlipParams,
    pub source: Option<ObjectId>,
    pub source_label: String,
    pub replace_source: bool,
    pub result: Option<QuadFlipResult>,
}

#[derive(Debug, Clone, Default)]
pub struct BooleanBuilderState {
    pub params: BooleanBuilderParams,
    pub obj1: Vec<ObjectId>,
    pub obj2: Vec<ObjectId>,
    pub obj1_checks: Vec<(ObjectId, SolidCheckReport)>,
    pub obj2_checks: Vec<(ObjectId, SolidCheckReport)>,
    pub result: Option<BooleanBuilderResult>,
}

/// Active staged session shared by `CutToFingerRail`, `PlaneAndCube`, `QuadFlip`, and `BooleanBuilder`.
#[derive(Debug, Clone)]
pub struct RingCutterSession {
    pub tool: RingCutterTool,
    pub pick_mode: RingCutterPickMode,
    pub finger: FingerRailState,
    pub plane_cube: PlaneCubeState,
    pub quad_flip: QuadFlipState,
    pub boolean_builder: BooleanBuilderState,
    pub message: String,
    pub last_error: Option<String>,
    pub last_committed_ids: Vec<ObjectId>,
    pub undo_len_at_commit: Option<usize>,
}

impl RingCutterSession {
    pub fn new(tool: RingCutterTool) -> Self {
        let mut quad_flip = QuadFlipState::default();
        quad_flip.replace_source = true;
        // The four quarters are wanted as one watertight solid, the way the manual ends the command.
        quad_flip.params.join_solid = true;
        Self {
            tool,
            pick_mode: RingCutterPickMode::None,
            finger: FingerRailState::default(),
            plane_cube: PlaneCubeState::default(),
            quad_flip,
            boolean_builder: BooleanBuilderState::default(),
            message: format!("{} ready", tool.label()),
            last_error: None,
            last_committed_ids: Vec::new(),
            undo_len_at_commit: None,
        }
    }

    pub fn needs_pick(&self) -> bool {
        self.pick_mode != RingCutterPickMode::None
    }

    /// Nothing can be shown yet: the step still waits for its first object.
    pub fn waits_for_first_pick(&self) -> bool {
        match self.pick_mode {
            RingCutterPickMode::FingerRailTarget => self.finger.targets.is_empty(),
            RingCutterPickMode::PlaneCubeTarget => self.plane_cube.targets.is_empty(),
            _ => self.needs_pick(),
        }
    }

    pub fn preview_meshes(&self) -> Vec<Mesh> {
        match self.tool {
            RingCutterTool::CutToFingerRail => {
                let mut out = Vec::new();
                if let Some(cyl) = &self.finger.cylinder_mesh {
                    out.push(cyl.clone());
                }
                if let Some(cut) = &self.finger.cut_result {
                    out.extend(cut.results.iter().cloned());
                }
                out
            }
            RingCutterTool::PlaneAndCube => self
                .plane_cube
                .body
                .as_ref()
                .map(|b| vec![b.mesh.clone()])
                .unwrap_or_default(),
            RingCutterTool::QuadFlip => self
                .quad_flip
                .result
                .as_ref()
                .map(|r| r.meshes.clone())
                .unwrap_or_default(),
            RingCutterTool::BooleanBuilder => self
                .boolean_builder
                .result
                .as_ref()
                .map(|r| r.results.clone())
                .unwrap_or_default(),
        }
    }
}

fn transform_point(t: &Transform, p: Point3) -> Point3 {
    let m = &t.0;
    [
        m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + m[0][3],
        m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + m[1][3],
        m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3],
    ]
}

fn newell_normal(points: &[Point3]) -> Point3 {
    let mut n = [0.0; 3];
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if len > 1.0e-9 {
        [n[0] / len, n[1] / len, n[2] / len]
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn parse_bool(value: &str, label: &'static str) -> Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "yes" | "on" | "true" | "1" | "preserve" | "keep" => Ok(true),
        "no" | "off" | "false" | "0" | "remove" => Ok(false),
        _ => Err(Error::Invalid(label)),
    }
}

fn parse_num(value: &str, label: &'static str) -> Result<f64> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or(Error::Invalid(label))
}

/// Whether the exact-solid path or the mesh path can cut this object.
fn takes_cut(geometry: &Geometry) -> bool {
    super::gem_cutters::cut_target(geometry).is_some()
}

/// A cutting plane as a flat surface a Split takes, from the corners of its preview.
fn plane_surface(mesh: &Mesh) -> Result<Geometry> {
    let [a, b, c, d] = mesh.vertices[..] else {
        return Err(Error::Invalid("cutting plane"));
    };
    let length = |p: Point3, q: Point3| -> f64 { (0..3).map(|i| (p[i] - q[i]).powi(2)).sum::<f64>().sqrt() };
    let (u, v) = (length(a, b), length(a, d));
    Ok(Geometry::Surface(om9_core::geometry::NurbsSurface {
        degree: [1, 1],
        size: [2, 2],
        poles: vec![a, d, b, c],
        weights: vec![1.0; 4],
        knots: [vec![0.0, 0.0, u, u], vec![0.0, 0.0, v, v]],
        domain: [[0.0, u], [0.0, v]],
        periodic: [false, false],
        reversed: false,
    }))
}

fn world_mesh_for_entity(entity: &Entity) -> Result<Mesh> {
    let Geometry::Mesh(mesh) = &entity.geometry else {
        return Err(Error::Invalid("expected mesh entity"));
    };
    place_mesh(mesh, &entity.placement)
}

impl Controller {
    /// Open one of the 4 ring/utility cutter builders (`CutToFingerRail`, `PlaneAndCube`, `QuadFlip`, `BooleanBuilder`).
    pub fn dispatch_ring_cutter(&mut self, feature: &str) -> Result<()> {
        if self.is_running() {
            return Err(Error::Busy);
        }
        let tool = RingCutterTool::from_feature(feature).ok_or(Error::Unsupported("ring cutter"))?;
        self.command_run = self.command_run.wrapping_add(1);
        let mut session = RingCutterSession::new(tool);
        let selected = self.selected_ordered();

        match tool {
            RingCutterTool::CutToFingerRail => {
                // Separate selected curves (custom ring rail) vs meshes (cut targets).
                let mut picked_curve: Option<ObjectId> = None;
                let mut mesh_targets = Vec::new();
                for id in &selected {
                    if let Some(entity) = self.document().entities.get(id) {
                        match &entity.geometry {
                            Geometry::Curve(_) if picked_curve.is_none() => {
                                picked_curve = Some(*id);
                            }
                            geometry if takes_cut(geometry) => mesh_targets.push(*id),
                            _ => {}
                        }
                    }
                }
                session.finger.targets = mesh_targets;
                if let Some(curve_id) = picked_curve {
                    self.bind_finger_rail_curve(&mut session, curve_id)?;
                } else {
                    self.bind_document_ring_rail(&mut session);
                    if session.finger.radius_mm.is_none() && session.finger.rail_points.is_empty() {
                        session.pick_mode = RingCutterPickMode::FingerRailCurve;
                        session.message =
                            "No Ring Rail found — select or pick a closed rail curve".to_owned();
                    }
                }
                if session.pick_mode == RingCutterPickMode::None && session.finger.targets.is_empty() {
                    session.pick_mode = RingCutterPickMode::FingerRailTarget;
                }
            }
            RingCutterTool::PlaneAndCube => {
                session.plane_cube.targets = selected
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.document()
                            .entities
                            .get(id)
                            .is_some_and(|e| takes_cut(&e.geometry))
                    })
                    .collect();
            }
            RingCutterTool::QuadFlip => {
                let mesh_id = selected.iter().copied().find(|id| {
                    self.document()
                        .entities
                        .get(id)
                        .is_some_and(|e| takes_cut(&e.geometry))
                });
                if let Some(id) = mesh_id {
                    let entity = &self.document().entities[&id];
                    session.quad_flip.source = Some(id);
                    session.quad_flip.source_label = entity.label.clone();
                } else {
                    session.pick_mode = RingCutterPickMode::QuadFlipSource;
                    session.message = "Pick the object to split & mirror across F4".to_owned();
                }
            }
            RingCutterTool::BooleanBuilder => {
                let meshes: Vec<ObjectId> = selected
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.document()
                            .entities
                            .get(id)
                            .is_some_and(|e| matches!(e.geometry, Geometry::Mesh(_)))
                    })
                    .collect();
                if meshes.len() >= 2 {
                    session.boolean_builder.obj1 = vec![meshes[0]];
                    session.boolean_builder.obj2 = meshes[1..].to_vec();
                } else if meshes.len() == 1 {
                    session.boolean_builder.obj1 = vec![meshes[0]];
                    session.pick_mode = RingCutterPickMode::BooleanObj2;
                } else {
                    session.pick_mode = RingCutterPickMode::BooleanObj1;
                }
            }
        }

        // With the Ring Rail and the objects known there is nothing to ask: the objects are cut.
        let run_now = tool == RingCutterTool::CutToFingerRail
            && session.finger.using_ring_rail
            && !session.finger.targets.is_empty();
        self.ring_cutters = Some(session);
        if run_now {
            return self.ring_cutter_commit();
        }
        let _ = self.ring_cutter_recompute();
        if let Some(s) = &self.ring_cutters {
            self.report_measurement(Measurement::with_text(
                tool.feature(),
                0.0,
                MeasureUnit::Count,
                s.message.clone(),
            ));
        }
        Ok(())
    }

    fn bind_document_ring_rail(&self, session: &mut RingCutterSession) {
        if let Ok(Some(rail_id)) = self.current_ring_rail()
            && let Ok(Some((_, radius_mm))) = self.finger_cylinder_ring_rail()
        {
            let label = self
                .document()
                .entities
                .get(&rail_id)
                .map(|e| e.label.clone())
                .unwrap_or_else(|| "Ring Rail".to_owned());
            session.finger.rail_curve_id = Some(rail_id);
            session.finger.rail_label = format!("{label} (Ø{:.2} mm)", radius_mm * 2.0);
            session.finger.using_ring_rail = true;
            session.finger.radius_mm = Some(radius_mm);
            session.finger.rail_center = [0.0, 0.0, 0.0];
            session.finger.rail_normal = [0.0, 1.0, 0.0];
            session.finger.rail_x_axis = [1.0, 0.0, 0.0];
            session.finger.rail_points.clear();
        }
    }

    fn bind_finger_rail_curve(
        &self,
        session: &mut RingCutterSession,
        curve_id: ObjectId,
    ) -> Result<()> {
        let entity = self
            .document()
            .entities
            .get(&curve_id)
            .ok_or(Error::Missing("ring rail curve"))?;
        let Geometry::Curve(curve) = &entity.geometry else {
            return Err(Error::Invalid("finger rail needs a closed curve"));
        };
        if let Ok(Some(current)) = self.current_ring_rail()
            && current == curve_id
            && let Ok(Some((_, radius_mm))) = self.finger_cylinder_ring_rail()
        {
            session.finger.rail_curve_id = Some(curve_id);
            session.finger.rail_label = format!("{} (Ø{:.2} mm)", entity.label, radius_mm * 2.0);
            session.finger.using_ring_rail = true;
            session.finger.radius_mm = Some(radius_mm);
            session.finger.rail_center = [0.0, 0.0, 0.0];
            session.finger.rail_normal = [0.0, 1.0, 0.0];
            session.finger.rail_x_axis = [1.0, 0.0, 0.0];
            session.finger.rail_points.clear();
            return Ok(());
        }
        let samples = session.finger.params.segments.max(64);
        let pts = om9_core::surface_kernel::sample_curve(curve, samples, self.coordinator.limits())?;
        let world_pts: Vec<Point3> = pts
            .into_iter()
            .map(|p| transform_point(&entity.placement, p))
            .collect();
        if world_pts.len() < 3 {
            return Err(Error::Invalid("finger rail curve too short"));
        }
        let n = newell_normal(&world_pts);
        session.finger.rail_curve_id = Some(curve_id);
        session.finger.rail_label = entity.label.clone();
        session.finger.using_ring_rail = false;
        session.finger.radius_mm = None;
        session.finger.rail_normal = n;
        session.finger.rail_points = world_pts;
        Ok(())
    }

    pub fn ring_cutter_session(&self) -> Option<&RingCutterSession> {
        self.ring_cutters.as_ref()
    }

    pub fn ring_cutter_session_mut(&mut self) -> Option<&mut RingCutterSession> {
        self.ring_cutters.as_mut()
    }

    pub fn ring_cutter_needs_pick(&self) -> bool {
        self.ring_cutters
            .as_ref()
            .is_some_and(RingCutterSession::needs_pick)
    }

    pub fn ring_cutter_cancel(&mut self) {
        self.ring_cutters = None;
    }

    pub fn ring_cutter_reset(&mut self) -> Result<()> {
        let Some(mut session) = self.ring_cutters.take() else {
            return Err(Error::Missing("cutter session"));
        };
        match session.tool {
            RingCutterTool::CutToFingerRail => {
                session.finger.params = FingerRailCutterParams::default();
            }
            RingCutterTool::PlaneAndCube => {
                session.plane_cube.params = PlaneCubeParams::default();
                session.plane_cube.boolean_cut = false;
                session.plane_cube.keep_cutter = true;
            }
            RingCutterTool::QuadFlip => {
                session.quad_flip.params = QuadFlipParams { join_solid: true, ..QuadFlipParams::default() };
                session.quad_flip.replace_source = true;
            }
            RingCutterTool::BooleanBuilder => {
                session.boolean_builder.params = BooleanBuilderParams::default();
            }
        }
        session.last_error = None;
        self.ring_cutters = Some(session);
        self.ring_cutter_recompute()
    }

    /// Recompute live preview meshes and watertight diagnostics for the active ring/utility cutter.
    pub fn ring_cutter_recompute(&mut self) -> Result<()> {
        let mut session = self
            .ring_cutters
            .take()
            .ok_or(Error::Missing("cutter session"))?;
        let res = self.recompute_ring_cutter_inner(&mut session);
        if let Err(ref err) = res {
            session.last_error = Some(err.to_string());
        } else {
            session.last_error = None;
        }
        self.ring_cutters = Some(session);
        res
    }

    fn recompute_ring_cutter_inner(&self, session: &mut RingCutterSession) -> Result<()> {
        let csg = CsgOptions::default();
        match session.tool {
            RingCutterTool::CutToFingerRail => {
                session.finger.params.validate()?;
                session.finger.cylinder_mesh = None;
                session.finger.cut_result = None;
                let cylinder = if let Some(radius) = session.finger.radius_mm {
                    build_finger_cylinder_from_circle(
                        session.finger.rail_center,
                        session.finger.rail_normal,
                        session.finger.rail_x_axis,
                        radius,
                        &session.finger.params,
                    )?
                } else if !session.finger.rail_points.is_empty() {
                    build_finger_cylinder_from_curve(
                        &session.finger.rail_points,
                        session.finger.rail_normal,
                        &session.finger.params,
                    )?
                } else {
                    session.message =
                        "Cut to Finger Rail: select/pick a Ring Rail or closed curve".to_owned();
                    return Ok(());
                };

                let mut world_targets = Vec::new();
                for id in &session.finger.targets {
                    if let Some(entity) = self.document().entities.get(id)
                        && matches!(entity.geometry, Geometry::Mesh(_))
                    {
                        world_targets.push(world_mesh_for_entity(entity)?);
                    }
                }
                if world_targets.is_empty() {
                    session.message = if session.finger.targets.is_empty() {
                        format!("{}: select the objects to cut", session.finger.rail_label)
                    } else {
                        format!("{}: {} to cut", session.finger.rail_label, session.finger.targets.len())
                    };
                } else {
                    let cut = cut_targets_with_cylinder(
                        &world_targets,
                        &cylinder,
                        session.finger.params.keep_cutter,
                        csg,
                    )?;
                    session.message = cut.summary.clone();
                    session.finger.cut_result = Some(cut);
                }
                session.finger.cylinder_mesh = Some(cylinder);
                Ok(())
            }
            RingCutterTool::PlaneAndCube => {
                session.plane_cube.params.validate()?;
                let body = build_plane_cube(&session.plane_cube.params)?;
                session.plane_cube.cut_results.clear();
                if session.plane_cube.boolean_cut && body.kind.is_plane() {
                    return Err(Error::Invalid("a cutting plane has no volume to subtract: create it and run Split, or choose a cube"));
                }
                if session.plane_cube.boolean_cut && !session.plane_cube.targets.is_empty() {
                    let cutter_solid = build_boolean_cutter_solid(&session.plane_cube.params)?;
                    let solid_cutter = om9_core::settings::triangulate_mesh(&cutter_solid)?;
                    for &tid in &session.plane_cube.targets {
                        let entity = self
                            .document()
                            .entities
                            .get(&tid)
                            .ok_or(Error::Stale("plane cube target"))?;
                        // An exact solid is cut once, when the command finishes.
                        if !matches!(entity.geometry, Geometry::Mesh(_)) {
                            continue;
                        }
                        let world_target = world_mesh_for_entity(entity)?;
                        let tri_target = om9_core::settings::triangulate_mesh(&world_target)?;
                        let (cut, report) = mesh_boolean(
                            &tri_target,
                            &solid_cutter,
                            BooleanOp::Difference,
                            csg,
                        )?;
                        if cut.faces.is_empty() || report.output_triangles == 0 {
                            return Err(Error::Invalid("plane/cube boolean cut empty"));
                        }
                        session.plane_cube.cut_results.push((tid, cut));
                    }
                    session.message = format!(
                        "{}: {} target{} cut",
                        body.kind.label(),
                        session.plane_cube.targets.len(),
                        if session.plane_cube.targets.len() == 1 { "" } else { "s" }
                    );
                } else {
                    session.message = body.summary.clone();
                }
                session.plane_cube.body = Some(body);
                Ok(())
            }
            RingCutterTool::QuadFlip => {
                let Some(src_id) = session.quad_flip.source else {
                    session.quad_flip.result = None;
                    session.message = "Quad Flip: pick or select one solid mesh".to_owned();
                    return Ok(());
                };
                let entity = self
                    .document()
                    .entities
                    .get(&src_id)
                    .ok_or(Error::Stale("quad flip source"))?;
                if !matches!(entity.geometry, Geometry::Mesh(_)) {
                    // The exact solid is split and mirrored when the command is applied.
                    session.quad_flip.result = None;
                    session.message = format!(
                        "Quad Flip: {} of {} into all four quadrants",
                        session.quad_flip.params.quadrant.label(),
                        entity.label
                    );
                    return Ok(());
                }
                let world_mesh = world_mesh_for_entity(entity)?;
                let result = quad_flip_mesh(&world_mesh, &session.quad_flip.params, csg)?;
                session.message = result.summary.clone();
                session.quad_flip.result = Some(result);
                Ok(())
            }
            RingCutterTool::BooleanBuilder => {
                session.boolean_builder.params.validate()?;
                session.boolean_builder.obj1_checks.clear();
                session.boolean_builder.obj2_checks.clear();
                let mut objs = Vec::new();
                for &id in &session.boolean_builder.obj1 {
                    if let Some(entity) = self.document().entities.get(&id)
                        && matches!(entity.geometry, Geometry::Mesh(_))
                    {
                        let world = world_mesh_for_entity(entity)?;
                        let check = check_solid(&entity.label, &world);
                        session.boolean_builder.obj1_checks.push((id, check));
                        objs.push((entity.label.clone(), world));
                    }
                }
                let mut cutters = Vec::new();
                for &id in &session.boolean_builder.obj2 {
                    if let Some(entity) = self.document().entities.get(&id)
                        && matches!(entity.geometry, Geometry::Mesh(_))
                    {
                        let world = world_mesh_for_entity(entity)?;
                        let check = check_solid(&entity.label, &world);
                        session.boolean_builder.obj2_checks.push((id, check));
                        cutters.push((entity.label.clone(), world));
                    }
                }
                if objs.is_empty() || cutters.is_empty() {
                    session.boolean_builder.result = None;
                    session.message = format!(
                        "Boolean Builder ({}): {} Object 1 · {} Object 2",
                        session.boolean_builder.params.op.label(),
                        objs.len(),
                        cutters.len()
                    );
                    return Ok(());
                }
                let res = execute_boolean_builder(
                    &objs,
                    &cutters,
                    &session.boolean_builder.params,
                    csg,
                )?;
                session.message = res.summary.clone();
                session.boolean_builder.result = Some(res);
                Ok(())
            }
        }
    }

    /// Execute the active session's transaction while optionally keeping the panel open (useful
    /// for Quad Flip / Boolean Builder iterative Undo & Select workflows).
    pub fn ring_cutter_apply_in_session(&mut self) -> Result<()> {
        let mut session = self
            .ring_cutters
            .take()
            .ok_or(Error::Missing("cutter session"))?;
        let res = self.commit_ring_cutter_inner(&mut session);
        if let Err(ref err) = res {
            session.last_error = Some(err.to_string());
        }
        self.ring_cutters = Some(session);
        res
    }

    /// Commit and close the active ring/utility cutter session in a single host transaction.
    pub fn ring_cutter_commit(&mut self) -> Result<()> {
        let mut session = self
            .ring_cutters
            .take()
            .ok_or(Error::Missing("cutter session"))?;
        match self.commit_ring_cutter_inner(&mut session) {
            Ok(()) => Ok(()),
            Err(err) => {
                session.last_error = Some(err.to_string());
                self.ring_cutters = Some(session);
                Err(err)
            }
        }
    }

    fn commit_ring_cutter_inner(&mut self, session: &mut RingCutterSession) -> Result<()> {
        self.recompute_ring_cutter_inner(session)?;
        let layer = self.document().current_layer;
        let doc_id = self.document().id;
        let mut mutations = Vec::new();
        let mut created_ids = Vec::new();
        let mut value_mm3;
        #[cfg(feature = "occt-brep")]
        let mut brep_guards = Vec::new();

        match session.tool {
            RingCutterTool::CutToFingerRail => {
                let cyl = session
                    .finger
                    .cylinder_mesh
                    .clone()
                    .ok_or(Error::Missing("ring rail or closed rail curve"))?;
                if session.finger.targets.is_empty() && !session.finger.params.keep_cutter {
                    session.pick_mode = RingCutterPickMode::FingerRailTarget;
                    return Err(Error::Missing("select the objects to cut to the finger rail"));
                }
                if !session.finger.targets.is_empty() {
                    value_mm3 = session.finger.cut_result.as_ref().map_or(0.0, |cut| cut.total_removed_mm3);
                    #[cfg(feature = "occt-brep")]
                    {
                        let record = serde_json::json!({
                            "version": CUTTER_PAYLOAD_VERSION,
                            "kind": "cut_to_finger_rail",
                            "rail": session.finger.rail_label,
                            "keep_cutter": session.finger.params.keep_cutter,
                        });
                        value_mm3 += self.exact_cuts(&session.finger.targets, &cyl, &record, &mut mutations, &mut brep_guards)?;
                    }
                    let meshes: Vec<ObjectId> = session.finger.targets.iter().copied()
                        .filter(|id| self.document().entities.get(id).is_some_and(|e| matches!(e.geometry, Geometry::Mesh(_))))
                        .collect();
                    for (&tid, world_next) in meshes
                        .iter()
                        .zip(session.finger.cut_result.iter().flat_map(|cut| cut.results.iter()))
                    {
                        let entity = self
                            .document()
                            .entities
                            .get(&tid)
                            .ok_or(Error::Stale("finger rail target"))?;
                        let source = self.document().stamp(tid)?;
                        let inv = invert_transform(&entity.placement)?;
                        let local_next = place_mesh(world_next, &inv)?;
                        let mut extensions = entity.extensions.clone();
                        let record = serde_json::json!({
                            "version": CUTTER_PAYLOAD_VERSION,
                            "kind": "cut_to_finger_rail",
                            "rail": session.finger.rail_label,
                            "keep_cutter": session.finger.params.keep_cutter,
                        })
                        .to_string();
                        extensions.insert(
                            CUTTER_CUT_SLOT.to_owned(),
                            Extension::new(CUTTER_PAYLOAD_VERSION, record)?,
                        );
                        mutations.push(Mutation::Geometry {
                            source,
                            geometry: Geometry::Mesh(local_next),
                        });
                        mutations.push(Mutation::Extensions { source, extensions });
                    }
                    if session.finger.params.keep_cutter {
                        let mut entity =
                            Entity::new("Finger Rail Cutter", Geometry::Mesh(cyl), layer);
                        let record = serde_json::to_string(&session.finger.params)
                            .map_err(|_| Error::Invalid("finger rail payload"))?;
                        entity.extensions.insert(
                            CUTTER_EXTENSION_SLOT.to_owned(),
                            Extension::new(CUTTER_PAYLOAD_VERSION, record)?,
                        );
                        created_ids.push(entity.id);
                        mutations.push(Mutation::Insert {
                            document: doc_id,
                            entity,
                        });
                    }
                } else {
                    value_mm3 = om9_core::cutters::volume_mm3(&cyl).unwrap_or(0.0);
                    let mut entity = Entity::new("Finger Rail Cutter", Geometry::Mesh(cyl), layer);
                    let record = serde_json::to_string(&session.finger.params)
                        .map_err(|_| Error::Invalid("finger rail payload"))?;
                    entity.extensions.insert(
                        CUTTER_EXTENSION_SLOT.to_owned(),
                        Extension::new(CUTTER_PAYLOAD_VERSION, record)?,
                    );
                    created_ids.push(entity.id);
                    mutations.push(Mutation::Insert {
                        document: doc_id,
                        entity,
                    });
                }
            }
            RingCutterTool::PlaneAndCube => {
                let body = session
                    .plane_cube
                    .body
                    .clone()
                    .ok_or(Error::Invalid("plane/cube body missing"))?;
                value_mm3 = body.volume_mm3;
                let cuts = session.plane_cube.boolean_cut;
                if cuts && session.plane_cube.targets.is_empty() {
                    session.pick_mode = RingCutterPickMode::PlaneCubeTarget;
                    return Err(Error::Missing("select the object to cut"));
                }
                #[cfg(feature = "occt-brep")]
                if cuts {
                    let record = serde_json::json!({
                        "version": CUTTER_PAYLOAD_VERSION,
                        "kind": "plane_and_cube_cutter",
                        "shape": body.kind.label(),
                    });
                    self.exact_cuts(&session.plane_cube.targets, &body.mesh, &record, &mut mutations, &mut brep_guards)?;
                }
                if session.plane_cube.boolean_cut && !session.plane_cube.cut_results.is_empty() {
                    for (tid, world_next) in &session.plane_cube.cut_results {
                        let entity = self
                            .document()
                            .entities
                            .get(tid)
                            .ok_or(Error::Stale("plane cube target"))?;
                        let source = self.document().stamp(*tid)?;
                        let inv = invert_transform(&entity.placement)?;
                        let local_next = place_mesh(world_next, &inv)?;
                        let mut extensions = entity.extensions.clone();
                        let record = serde_json::json!({
                            "version": CUTTER_PAYLOAD_VERSION,
                            "kind": "plane_and_cube_cutter",
                            "shape": body.kind.label(),
                        })
                        .to_string();
                        extensions.insert(
                            CUTTER_CUT_SLOT.to_owned(),
                            Extension::new(CUTTER_PAYLOAD_VERSION, record)?,
                        );
                        mutations.push(Mutation::Geometry {
                            source,
                            geometry: Geometry::Mesh(local_next),
                        });
                        mutations.push(Mutation::Extensions { source, extensions });
                    }
                }
                if !cuts || session.plane_cube.keep_cutter {
                    let geometry = if body.kind.is_plane() { plane_surface(&body.mesh)? } else { Geometry::Mesh(body.mesh) };
                    let mut entity = Entity::new(body.kind.label(), geometry, layer);
                    let record = serde_json::to_string(&session.plane_cube.params)
                        .map_err(|_| Error::Invalid("plane cube payload"))?;
                    entity.extensions.insert(
                        CUTTER_EXTENSION_SLOT.to_owned(),
                        Extension::new(CUTTER_PAYLOAD_VERSION, record)?,
                    );
                    created_ids.push(entity.id);
                    mutations.push(Mutation::Insert {
                        document: doc_id,
                        entity,
                    });
                }
            }
            RingCutterTool::QuadFlip => {
                let src_id = session
                    .quad_flip
                    .source
                    .ok_or(Error::Missing("quad flip source"))?;
                #[cfg(feature = "occt-brep")]
                if self.document().entities.get(&src_id).is_some_and(|e| matches!(e.geometry, Geometry::Brep(_))) {
                    let (bodies, volume) = self.exact_quad_flip(src_id, &session.quad_flip.params)?;
                    value_mm3 = volume;
                    let many = bodies.len() > 1;
                    for (index, body) in bodies.into_iter().enumerate() {
                        let (body, guard) = self.reserve_solid_candidate(body)?;
                        brep_guards.push(guard);
                        if index == 0 && session.quad_flip.replace_source {
                            created_ids.push(src_id);
                            mutations.push(Mutation::GeometryPlacement {
                                source: self.document().stamp(src_id)?,
                                geometry: Geometry::Brep(body),
                                placement: Transform::identity(),
                            });
                            continue;
                        }
                        let label = if many { format!("{} Quad {}", session.quad_flip.source_label, index + 1) }
                            else { session.quad_flip.source_label.clone() };
                        let entity = Entity::new(label, Geometry::Brep(body), layer);
                        created_ids.push(entity.id);
                        mutations.push(Mutation::Insert { document: doc_id, entity });
                    }
                    session.message = format!("Quad Flip ({}): {} · {volume:.3} mm³", session.quad_flip.params.quadrant.label(),
                        if many { "4 solids" } else { "1 closed solid" });
                    return self.finish_ring_cutter(session, mutations, created_ids, value_mm3, brep_guards);
                }
                let res = session
                    .quad_flip
                    .result
                    .clone()
                    .ok_or(Error::Invalid("quad flip preview missing"))?;
                value_mm3 = res.total_volume_mm3;
                if session.quad_flip.replace_source {
                    let source = self.document().stamp(src_id)?;
                    let mut iter = res.meshes.into_iter();
                    if let Some(first) = iter.next() {
                        created_ids.push(src_id);
                        mutations.push(Mutation::GeometryPlacement {
                            source,
                            geometry: Geometry::Mesh(first),
                            placement: Transform::identity(),
                        });
                    }
                    for (idx, mesh) in iter.enumerate() {
                        let label = format!("{} Quad {}", session.quad_flip.source_label, idx + 2);
                        let entity = Entity::new(label, Geometry::Mesh(mesh), layer);
                        created_ids.push(entity.id);
                        mutations.push(Mutation::Insert {
                            document: doc_id,
                            entity,
                        });
                    }
                } else {
                    for (idx, mesh) in res.meshes.into_iter().enumerate() {
                        let label = format!("{} Quad {}", session.quad_flip.source_label, idx + 1);
                        let entity = Entity::new(label, Geometry::Mesh(mesh), layer);
                        created_ids.push(entity.id);
                        mutations.push(Mutation::Insert {
                            document: doc_id,
                            entity,
                        });
                    }
                }
            }
            RingCutterTool::BooleanBuilder => {
                let res = session
                    .boolean_builder
                    .result
                    .clone()
                    .ok_or(Error::Missing("boolean builder requires Object 1 and Object 2"))?;
                value_mm3 = res.total_volume_mm3;
                for (&oid, world_next) in session
                    .boolean_builder
                    .obj1
                    .iter()
                    .zip(res.results.iter())
                {
                    let entity = self
                        .document()
                        .entities
                        .get(&oid)
                        .ok_or(Error::Stale("boolean object 1"))?;
                    let source = self.document().stamp(oid)?;
                    let inv = invert_transform(&entity.placement)?;
                    let local_next = place_mesh(world_next, &inv)?;
                    created_ids.push(oid);
                    mutations.push(Mutation::Geometry {
                        source,
                        geometry: Geometry::Mesh(local_next),
                    });
                }
                if !session.boolean_builder.params.keep_cutter {
                    // Preserve any cutters that failed during One-by-One so the user can inspect them.
                    let failed_set: std::collections::BTreeSet<usize> = session
                        .boolean_builder
                        .result
                        .as_ref()
                        .map(|r| r.failed_cutters.iter().map(|(i, _)| *i).collect())
                        .unwrap_or_default();
                    for (idx, &cid) in session.boolean_builder.obj2.iter().enumerate() {
                        if !failed_set.contains(&idx)
                            && let Ok(source) = self.document().stamp(cid)
                        {
                            mutations.push(Mutation::Delete { source });
                        }
                    }
                }
            }
        }

        if mutations.is_empty() {
            return Err(Error::Invalid("ring cutter commit is empty"));
        }
        #[cfg(feature = "occt-brep")]
        return self.finish_ring_cutter(session, mutations, created_ids, value_mm3, brep_guards);
        #[cfg(not(feature = "occt-brep"))]
        {
            self.commit_utility_mutations(session.tool.transaction_label(), mutations)?;
            self.note_ring_cutter(session, created_ids, value_mm3);
            Ok(())
        }
    }

    #[cfg(feature = "occt-brep")]
    fn finish_ring_cutter(
        &mut self,
        session: &mut RingCutterSession,
        mutations: Vec<Mutation>,
        created_ids: Vec<ObjectId>,
        value_mm3: f64,
        mut guards: Vec<om9_core::transaction::ExternalMemoryReservation>,
    ) -> Result<()> {
        if guards.is_empty() {
            self.commit_utility_mutations(session.tool.transaction_label(), mutations)?;
        } else {
            let selected = self.selected_ordered();
            let result = self.commit_solid_result_with_reserved_sources(session.tool.feature(),
                session.tool.transaction_label(), mutations, Some(selected), &mut guards);
            if result.is_err() {
                self.coordinator.prune_orphaned_brep_representations();
            }
            result?;
        }
        self.note_ring_cutter(session, created_ids, value_mm3);
        Ok(())
    }

    fn note_ring_cutter(&mut self, session: &mut RingCutterSession, created_ids: Vec<ObjectId>, value_mm3: f64) {
        session.last_committed_ids = created_ids;
        session.undo_len_at_commit = Some(self.coordinator().undo_len());
        session.last_error = None;
        self.report_measurement(Measurement::with_text(
            session.tool.feature(),
            value_mm3,
            MeasureUnit::CubicMillimetre,
            session.message.clone(),
        ));
    }

    /// Cut the exact solids among `targets` with one world cutter body; returns the volume removed.
    /// An object the cutter does not reach is an error, as an unchanged object looks like a cut
    /// that failed.
    #[cfg(feature = "occt-brep")]
    fn exact_cuts(
        &self,
        targets: &[ObjectId],
        cutter: &Mesh,
        record: &serde_json::Value,
        mutations: &mut Vec<Mutation>,
        guards: &mut Vec<om9_core::transaction::ExternalMemoryReservation>,
    ) -> Result<f64> {
        let limits = self.coordinator.limits();
        let volume = |body: &om9_core::brep::CanonicalBrep| -> Result<f64> {
            om9_kernel::creation::measure(body, limits)
                .map(|m| m.volume_mm3)
                .map_err(|error| Error::Io(format!("cutter volume: {error}")))
        };
        let mut removed = 0.0;
        for &target in targets {
            let Some(entity) = self.document().entities.get(&target) else { return Err(Error::Stale("cutter target")) };
            if !matches!(entity.geometry, Geometry::Brep(_)) {
                continue;
            }
            let before = volume(self.solid_brep(target)?)?;
            let (body, guard) = self.gem_cutter_brep_cut(target, std::slice::from_ref(cutter))?;
            let taken = before - volume(&body)?;
            if taken <= before.abs() * 1e-9 {
                drop(guard);
                return Err(Error::Io(format!("\"{}\" does not reach the cutter: nothing to remove", entity.label)));
            }
            removed += taken;
            guards.push(guard);
            let source = self.document().stamp(target)?;
            let mut extensions = entity.extensions.clone();
            extensions.insert(CUTTER_CUT_SLOT.to_owned(), Extension::new(CUTTER_PAYLOAD_VERSION, record.to_string())?);
            mutations.push(Mutation::Geometry { source, geometry: Geometry::Brep(body) });
            mutations.push(Mutation::Extensions { source, extensions });
        }
        Ok(removed)
    }

    /// The chosen Looking Down quarter of an exact solid and its three mirror images, in world
    /// coordinates: one closed solid when joined, else four.
    #[cfg(feature = "occt-brep")]
    fn exact_quad_flip(&self, id: ObjectId, params: &QuadFlipParams) -> Result<(Vec<om9_core::brep::Brep>, f64)> {
        use om9_kernel::{editing::{self, BooleanOp as SolidOp, BooleanOutcome}, transform_ops};
        let limits = self.coordinator.limits();
        let deflection = self.solid_output_deflection(id)?;
        let failed = |error: String| Error::Io(format!("quad flip: {error}"));
        let placement = self.document().entities.get(&id).ok_or(Error::Stale("quad flip source"))?.placement;
        let mut base = transform_ops::transform_brep(self.solid_brep(id)?, &placement, deflection, limits)
            .map_err(|e| failed(e.to_string()))?;
        if params.split_at_f4 {
            let reach = base.display().points.iter().flatten().fold(10.0_f64, |m, v| m.max(v.abs())) + 10.0;
            let (sx, sy) = params.quadrant.signs();
            let clip = om9_core::cutters::plane_cube::closed_box(
                [if sx > 0.0 { 0.0 } else { -reach }, if sy > 0.0 { 0.0 } else { -reach }, -reach],
                [if sx > 0.0 { reach } else { 0.0 }, if sy > 0.0 { reach } else { 0.0 }, reach],
            )?;
            let clip = om9_kernel::brep::from_mesh(&clip, deflection, limits).map_err(|e| failed(e.to_string()))?;
            base = match editing::boolean_checked(&base, &clip, SolidOp::Intersection, deflection, limits)
                .map_err(|e| failed(e.to_string()))? {
                BooleanOutcome::Body(body) => body,
                BooleanOutcome::Empty => return Err(Error::Invalid("the chosen quadrant holds no part of the object")),
            };
        }
        let mirrored = |normal: Point3, body: &om9_core::brep::Brep| -> Result<om9_core::brep::Brep> {
            let plane = transform_ops::mirror([0.0; 3], normal).map_err(|e| failed(e.to_string()))?;
            transform_ops::transform_brep(body, &plane, deflection, limits).map_err(|e| failed(e.to_string()))
        };
        // Joined: a half is made first and its mirror image is the other one, which saves a union.
        let joined = params.join_solid.then(|| -> Result<om9_core::brep::Brep> {
            let coarse = deflection.max(0.5);
            let half = super::mesh_solids::union_all(vec![mirrored([1.0, 0.0, 0.0], &base)?, base.clone()], coarse, limits)?;
            super::mesh_solids::union_all(vec![mirrored([0.0, 1.0, 0.0], &half)?, half], deflection, limits)
        });
        let bodies = if let Some(Ok(body)) = joined {
            vec![body]
        } else {
            let across = mirrored([1.0, 0.0, 0.0], &base)?;
            let down = mirrored([0.0, 1.0, 0.0], &base)?;
            let both = mirrored([0.0, 1.0, 0.0], &across)?;
            let four = vec![base, across, down, both];
            if params.join_solid { vec![super::mesh_solids::union_all(four, deflection, limits)?] } else { four }
        };
        let mut volume = 0.0;
        for body in &bodies {
            volume += om9_kernel::creation::measure(body, limits).map_err(|e| failed(e.to_string()))?.volume_mm3;
        }
        Ok((bodies, volume))
    }

    /// Undo the last committed Quad Flip / Boolean Builder operation made during this session.
    pub fn ring_cutter_undo_last(&mut self) -> Result<()> {
        let Some(expected) = self
            .ring_cutters
            .as_ref()
            .and_then(|s| s.undo_len_at_commit)
        else {
            return Err(Error::Missing("nothing to undo from this session"));
        };
        if self.coordinator().undo_len() != expected || expected == 0 {
            return Err(Error::Stale("session undo no longer at top of history"));
        }
        // Temporarily suspend the session flag while executing host Undo so `run_history_worker_blocking`
        // does not reject the undo with `Error::Busy`.
        let mut session = self.ring_cutters.take().expect("checked");
        let undo_res = self.undo();
        if undo_res.is_ok() {
            session.last_committed_ids.clear();
            session.undo_len_at_commit = None;
            session.message = format!("{}: undone", session.tool.label());
        }
        self.ring_cutters = Some(session);
        undo_res?;
        self.ring_cutter_recompute()
    }

    /// Select the objects produced/updated by the last commit (Quad Flip `Select` button).
    pub fn ring_cutter_select_last(&mut self) -> Result<()> {
        let ids: Vec<ObjectId> = self
            .ring_cutters
            .as_ref()
            .map(|s| {
                s.last_committed_ids
                    .iter()
                    .copied()
                    .filter(|id| self.document().entities.contains_key(id))
                    .collect()
            })
            .unwrap_or_default();
        if ids.is_empty() {
            return Err(Error::Missing("no committed result to select"));
        }
        self.select_objects(&ids)
    }

    /// Viewport object click while `ring_cutter_needs_pick()` is true.
    pub fn ring_cutter_pick_object(&mut self, id: ObjectId) -> Result<()> {
        let mut session = self
            .ring_cutters
            .take()
            .ok_or(Error::Missing("cutter session"))?;
        let mode = session.pick_mode;
        let entity = self
            .document()
            .entities
            .get(&id)
            .ok_or(Error::Missing("picked object"))?;
        let res = match mode {
            RingCutterPickMode::FingerRailCurve => {
                if !matches!(entity.geometry, Geometry::Curve(_)) {
                    Err(Error::Invalid("select a closed Ring Rail or curve"))
                } else {
                    self.bind_finger_rail_curve(&mut session, id)?;
                    session.pick_mode = if session.finger.targets.is_empty() {
                        RingCutterPickMode::FingerRailTarget
                    } else {
                        RingCutterPickMode::None
                    };
                    Ok(())
                }
            }
            RingCutterPickMode::FingerRailTarget => {
                if !takes_cut(&entity.geometry) {
                    Err(Error::Invalid("select a closed solid or mesh"))
                } else {
                    if !session.finger.targets.contains(&id) {
                        session.finger.targets.push(id);
                    }
                    // Several bodies are cut at once: the next click adds one more.
                    Ok(())
                }
            }
            RingCutterPickMode::PlaneCubeTarget => {
                if !takes_cut(&entity.geometry) {
                    Err(Error::Invalid("select a closed solid or mesh"))
                } else {
                    if !session.plane_cube.targets.contains(&id) {
                        session.plane_cube.targets.push(id);
                    }
                    // Several bodies are cut at once: the next click adds one more.
                    Ok(())
                }
            }
            RingCutterPickMode::QuadFlipSource => {
                if !takes_cut(&entity.geometry) {
                    Err(Error::Invalid("select a closed solid or mesh for Quad Flip"))
                } else {
                    session.quad_flip.source = Some(id);
                    session.quad_flip.source_label = entity.label.clone();
                    session.pick_mode = RingCutterPickMode::None;
                    Ok(())
                }
            }
            RingCutterPickMode::BooleanObj1 => {
                if !matches!(entity.geometry, Geometry::Mesh(_)) {
                    Err(Error::Invalid("select a solid mesh for Object 1"))
                } else {
                    if !session.boolean_builder.obj1.contains(&id) {
                        session.boolean_builder.obj1.push(id);
                        session.boolean_builder.obj2.retain(|c| *c != id);
                    }
                    session.pick_mode = RingCutterPickMode::None;
                    Ok(())
                }
            }
            RingCutterPickMode::BooleanObj2 => {
                if !matches!(entity.geometry, Geometry::Mesh(_)) {
                    Err(Error::Invalid("select a solid mesh for Object 2"))
                } else {
                    if !session.boolean_builder.obj2.contains(&id) {
                        session.boolean_builder.obj2.push(id);
                        session.boolean_builder.obj1.retain(|o| *o != id);
                    }
                    session.pick_mode = RingCutterPickMode::None;
                    Ok(())
                }
            }
            RingCutterPickMode::None => Ok(()),
        };
        self.ring_cutters = Some(session);
        res?;
        self.ring_cutter_recompute()
    }

    pub fn ring_cutter_load_selected_rail(&mut self) -> Result<()> {
        let selected_curve = self.selected_ordered().into_iter().find(|id| {
            self.document()
                .entities
                .get(id)
                .is_some_and(|e| matches!(e.geometry, Geometry::Curve(_)))
        });
        let mut session = self
            .ring_cutters
            .take()
            .ok_or(Error::Missing("cutter session"))?;
        if let Some(curve_id) = selected_curve {
            let res = self.bind_finger_rail_curve(&mut session, curve_id);
            session.pick_mode = RingCutterPickMode::None;
            self.ring_cutters = Some(session);
            res?;
            return self.ring_cutter_recompute();
        }
        self.bind_document_ring_rail(&mut session);
        if session.finger.radius_mm.is_some() {
            session.pick_mode = RingCutterPickMode::None;
            self.ring_cutters = Some(session);
            return self.ring_cutter_recompute();
        }
        self.ring_cutters = Some(session);
        Err(Error::Missing("select a Ring Rail or closed curve"))
    }

    pub fn ring_cutter_load_selected_targets(&mut self) -> Result<()> {
        let meshes: Vec<ObjectId> = self
            .selected_ordered()
            .into_iter()
            .filter(|id| {
                self.document()
                    .entities
                    .get(id)
                    .is_some_and(|e| takes_cut(&e.geometry))
            })
            .collect();
        if meshes.is_empty() {
            return Err(Error::Missing("select one or more objects to cut"));
        }
        let first_label = self
            .document()
            .entities
            .get(&meshes[0])
            .map(|e| e.label.clone())
            .unwrap_or_default();
        if let Some(session) = self.ring_cutters.as_mut() {
            match session.tool {
                RingCutterTool::CutToFingerRail => session.finger.targets = meshes,
                RingCutterTool::PlaneAndCube => session.plane_cube.targets = meshes,
                RingCutterTool::QuadFlip => {
                    session.quad_flip.source = Some(meshes[0]);
                    session.quad_flip.source_label = first_label;
                }
                RingCutterTool::BooleanBuilder => session.boolean_builder.obj1 = meshes,
            }
            session.pick_mode = RingCutterPickMode::None;
        }
        self.ring_cutter_recompute()
    }

    pub fn ring_cutter_load_selected_obj1(&mut self) -> Result<()> {
        let meshes: Vec<ObjectId> = self
            .selected_ordered()
            .into_iter()
            .filter(|id| {
                self.document()
                    .entities
                    .get(id)
                    .is_some_and(|e| matches!(e.geometry, Geometry::Mesh(_)))
            })
            .collect();
        if meshes.is_empty() {
            return Err(Error::Missing("select meshes for Object 1"));
        }
        if let Some(session) = self.ring_cutters.as_mut() {
            session.boolean_builder.obj2.retain(|id| !meshes.contains(id));
            session.boolean_builder.obj1 = meshes;
            session.pick_mode = RingCutterPickMode::None;
        }
        self.ring_cutter_recompute()
    }

    pub fn ring_cutter_load_selected_obj2(&mut self) -> Result<()> {
        let meshes: Vec<ObjectId> = self
            .selected_ordered()
            .into_iter()
            .filter(|id| {
                self.document()
                    .entities
                    .get(id)
                    .is_some_and(|e| matches!(e.geometry, Geometry::Mesh(_)))
            })
            .collect();
        if meshes.is_empty() {
            return Err(Error::Missing("select cutter meshes for Object 2"));
        }
        if let Some(session) = self.ring_cutters.as_mut() {
            session.boolean_builder.obj1.retain(|id| !meshes.contains(id));
            session.boolean_builder.obj2 = meshes;
            session.pick_mode = RingCutterPickMode::None;
        }
        self.ring_cutter_recompute()
    }

    /// Handle typed command-line text while a ring/utility cutter builder is open.
    pub(super) fn ring_cutter_text(&mut self, text: &str) -> Option<Result<()>> {
        let tool = self.ring_cutters.as_ref()?.tool;
        let trimmed = text.trim();
        let lower = trimmed.to_ascii_lowercase();
        if matches!(lower.as_str(), "cancel" | "esc") {
            self.ring_cutter_cancel();
            return Some(Ok(()));
        }
        if lower == "reset" {
            return Some(self.ring_cutter_reset());
        }
        if matches!(lower.as_str(), "enter" | "done") || trimmed.is_empty() {
            return Some(self.ring_cutter_commit());
        }
        if matches!(lower.as_str(), "apply" | "do" | "doboolean") {
            return Some(self.ring_cutter_apply_in_session());
        }
        if matches!(lower.as_str(), "undo" | "undoboolean") {
            return Some(self.ring_cutter_undo_last());
        }
        if matches!(lower.as_str(), "select" | "selectresult") {
            return Some(self.ring_cutter_select_last());
        }

        let Some((raw_key, raw_val)) = trimmed.split_once('=') else {
            return Some(match lower.as_str() {
                "pickrail" | "rail" => self.ring_cutter_load_selected_rail(),
                "picktarget" | "targets" => self.ring_cutter_load_selected_targets(),
                "obj1" | "object1" => self.ring_cutter_load_selected_obj1(),
                "obj2" | "object2" => self.ring_cutter_load_selected_obj2(),
                _ => {
                    if tool == RingCutterTool::PlaneAndCube
                        && let Ok(kind) = PlaneCubeKind::from_tag(trimmed)
                    {
                        if let Some(s) = self.ring_cutters.as_mut() {
                            s.plane_cube.params.kind = kind;
                        }
                        self.ring_cutter_recompute()
                    } else {
                        Err(Error::Invalid("ring cutter option"))
                    }
                }
            });
        };
        let key = raw_key
            .trim()
            .trim_start_matches('_')
            .to_ascii_lowercase()
            .replace([' ', '-', '_'], "");
        let val = raw_val.trim().trim_start_matches('_');

        let mut session = match self.ring_cutters.take() {
            Some(s) => s,
            None => return None,
        };
        let update: Result<()> = (|| {
            match session.tool {
                RingCutterTool::CutToFingerRail => match key.as_str() {
                    "length" | "extrudelength" => {
                        session.finger.params.extrude_length_mm = parse_num(val, "extrude length")?;
                    }
                    "clearance" => {
                        session.finger.params.clearance_mm = parse_num(val, "clearance")?;
                    }
                    "keepcutter" | "keep" | "preserve" => {
                        session.finger.params.keep_cutter = parse_bool(val, "keep cutter")?;
                    }
                    "segments" => {
                        let seg = parse_num(val, "segments")? as usize;
                        session.finger.params.segments = seg;
                    }
                    _ => return Err(Error::Invalid("finger rail cutter option")),
                },
                RingCutterTool::PlaneAndCube => match key.as_str() {
                    "kind" | "shape" | "cutter" => {
                        session.plane_cube.params.kind = PlaneCubeKind::from_tag(val)?;
                    }
                    "size" => {
                        session.plane_cube.params.size_mm = parse_num(val, "plane cube size")?;
                    }
                    "thickness" | "planethickness" => {
                        session.plane_cube.params.plane_thickness_mm =
                            parse_num(val, "plane thickness")?;
                    }
                    "offsetx" => {
                        session.plane_cube.params.offset_mm[0] = parse_num(val, "offset x")?;
                    }
                    "offsety" => {
                        session.plane_cube.params.offset_mm[1] = parse_num(val, "offset y")?;
                    }
                    "offsetz" => {
                        session.plane_cube.params.offset_mm[2] = parse_num(val, "offset z")?;
                    }
                    "boolean" | "cut" => {
                        session.plane_cube.boolean_cut = parse_bool(val, "boolean cut")?;
                        session.pick_mode = if session.plane_cube.boolean_cut && session.plane_cube.targets.is_empty() {
                            RingCutterPickMode::PlaneCubeTarget
                        } else {
                            RingCutterPickMode::None
                        };
                    }
                    "keepcutter" | "keep" | "preserve" => {
                        session.plane_cube.keep_cutter = parse_bool(val, "keep cutter")?;
                    }
                    _ => return Err(Error::Invalid("plane & cube option")),
                },
                RingCutterTool::QuadFlip => match key.as_str() {
                    "quad" | "quadrant" => {
                        session.quad_flip.params.quadrant = CutterQuad::from_tag(val)?;
                    }
                    "split" | "splitatf4" => {
                        session.quad_flip.params.split_at_f4 = parse_bool(val, "split at f4")?;
                    }
                    "join" | "joinsolid" => {
                        session.quad_flip.params.join_solid = parse_bool(val, "join solid")?;
                    }
                    "replace" | "replacesource" => {
                        session.quad_flip.replace_source = parse_bool(val, "replace source")?;
                    }
                    _ => return Err(Error::Invalid("quad flip option")),
                },
                RingCutterTool::BooleanBuilder => match key.as_str() {
                    "op" | "mode" | "operation" => {
                        session.boolean_builder.params.op = BooleanBuilderOp::from_tag(val)?;
                    }
                    "keepcutter" | "keepcutters" | "keep" => {
                        session.boolean_builder.params.keep_cutter =
                            parse_bool(val, "keep cutter")?;
                    }
                    "onebyone" => {
                        session.boolean_builder.params.one_by_one =
                            parse_bool(val, "one by one")?;
                    }
                    "forceboolean" | "force" => {
                        session.boolean_builder.params.force_boolean =
                            parse_bool(val, "force boolean")?;
                    }
                    "autoscale1" => {
                        session.boolean_builder.params.auto_obj1.scale_enabled =
                            parse_bool(val, "auto scale 1")?;
                    }
                    "autoscale1factor" => {
                        session.boolean_builder.params.auto_obj1.scale_factor =
                            parse_num(val, "auto scale 1 factor")?;
                        session.boolean_builder.params.auto_obj1.scale_enabled = true;
                    }
                    "autoscale2" => {
                        session.boolean_builder.params.auto_obj2.scale_enabled =
                            parse_bool(val, "auto scale 2")?;
                    }
                    "autoscale2factor" => {
                        session.boolean_builder.params.auto_obj2.scale_factor =
                            parse_num(val, "auto scale 2 factor")?;
                        session.boolean_builder.params.auto_obj2.scale_enabled = true;
                    }
                    "automove1" => {
                        session.boolean_builder.params.auto_obj1.move_enabled =
                            parse_bool(val, "auto move 1")?;
                    }
                    "automove2" => {
                        session.boolean_builder.params.auto_obj2.move_enabled =
                            parse_bool(val, "auto move 2")?;
                    }
                    _ => return Err(Error::Invalid("boolean builder option")),
                },
            }
            Ok(())
        })();

        self.ring_cutters = Some(session);
        if let Err(err) = update {
            return Some(Err(err));
        }
        if tool == RingCutterTool::BooleanBuilder {
            // Recompute preview best-effort so toggles (Op / OneByOne / KeepCutter) can be set in any order.
            let _ = self.ring_cutter_recompute();
            return Some(Ok(()));
        }
        Some(self.ring_cutter_recompute())
    }

    pub(super) fn ring_cutter_prompt(&self) -> Option<String> {
        let session = self.ring_cutters.as_ref()?;
        match session.pick_mode {
            RingCutterPickMode::FingerRailCurve => return Some("Select the Ring Rail or a closed curve".into()),
            RingCutterPickMode::FingerRailTarget if session.finger.targets.is_empty() => return Some("Select the objects to cut to the finger rail".into()),
            RingCutterPickMode::PlaneCubeTarget if session.plane_cube.targets.is_empty() => return Some("Select the object to cut".into()),
            RingCutterPickMode::QuadFlipSource => return Some("Select the object to quad flip".into()),
            _ => {}
        }
        Some(match session.tool {
            RingCutterTool::CutToFingerRail => format!(
                "{}: {} · Length {:.1} mm · Clearance {:.2} mm · KeepCutter={} (Enter = commit)",
                session.tool.label(),
                session.finger.rail_label,
                session.finger.params.extrude_length_mm,
                session.finger.params.clearance_mm,
                if session.finger.params.keep_cutter { "Yes" } else { "No" }
            ),
            RingCutterTool::PlaneAndCube => format!(
                "{}: {} · Size {:.1} mm. Kind = XPlane, YPlane, ZPlane, -X, +X, -Y, +Y, -Z, +Z, XQuad1 to XQuad4, YQuad1 to YQuad4, ZQuad1 to ZQuad4 (Enter = create)",
                session.tool.label(),
                session.plane_cube.params.kind.label(),
                session.plane_cube.params.size_mm,
            ),
            RingCutterTool::QuadFlip => format!(
                "{}: {} · Split={} · Join={} (Apply/Enter)",
                session.tool.label(),
                session.quad_flip.params.quadrant.short_label(),
                if session.quad_flip.params.split_at_f4 { "Yes" } else { "No" },
                if session.quad_flip.params.join_solid { "Yes" } else { "No" },
            ),
            RingCutterTool::BooleanBuilder => format!(
                "{}: {} · Obj1={} · Obj2={} · Keep={} (Do/Enter)",
                session.tool.label(),
                session.boolean_builder.params.op.label(),
                session.boolean_builder.obj1.len(),
                session.boolean_builder.obj2.len(),
                if session.boolean_builder.params.keep_cutter { "Yes" } else { "No" },
            ),
        })
    }

    /// Unused helper guard so `AutoAdjust` stays referenced if queried externally.
    pub fn default_auto_adjust() -> AutoAdjust {
        AutoAdjust::default()
    }
}
