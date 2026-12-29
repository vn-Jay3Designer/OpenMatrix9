// SPDX-License-Identifier: LGPL-2.1-or-later
//! The rest of the Matrix-style **Transform** menu for OM9 (Move, Rotate, Scale, Mirror and
//! the basic arrays are in `transform`):
//!
//! - matrices: Scale Non-Uniform, Scale by Plane, Orient 2 / 3 Points, Shear, Symmetry,
//!   Remap to CPlane, Move UVN, Make Down Facing (per stone);
//! - deformations (curves, surfaces and meshes are rebuilt in place): Bend, Taper, Twist,
//!   Stretch, Maelstrom, Soft Move, Set Points, Project to CPlane, Flow Along Curve / Surface,
//!   Smart Flow, Splop, Cage Edit;
//! - placements: Smart Flow Rigid, Smart Pattern, Array Along Curve / Surface / Curve on
//!   Surface, Orient on Surface, Orient Perpendicular to Curve, Create Cage.
//!
//! Every command follows the Matrix / Rhino flow (select objects, pick points, type values,
//! preview, Enter); results are one transaction.
mod place;
mod shape;
pub use shape::*;
use place::*;
use om9_addon_abi::session::{
    Event, Geo, Input, Interactive, ObjectMatrix, Replacement, Reply, Selected, TransformOp, Vec3,
    Want, add, apply, compose, cross, dist, dot, fmt, mirror, norm, rotation, scale, scale_about,
    sub, translation, unit,
};
use om9_addon_geom::cmd::{Collected, Flow, Show, deform_selection, deformed_preview};
use om9_addon_geom::gems::PlacedGem;
use om9_addon_geom::mesh::{self, Frame};
use om9_addon_geom::path::{Path, Target, frame_matrix};
use serde_json::json;
use std::f64::consts::PI;

pub const NONUNIFORM: &str = "TransformScaleNonUniformScale";
pub const SCALE_PLANE: &str = "TransformScaleScaleByPlane";
pub const ORIENT2: &str = "TransformOrient2Points";
pub const ORIENT3: &str = "TransformOrient3Points";
pub const SHEAR: &str = "TransformShear";
pub const SYMMETRY: &str = "TransformSymmetry";
pub const REMAP: &str = "TransformOrientRemaptoCPlane";
pub const MOVE_UVN: &str = "TransformMoveUVN";
pub const DOWN_FACING: &str = "BuilderMakeDownFacing";
pub const BEND: &str = "TransformBend";
pub const TAPER: &str = "TransformTaper";
pub const TWIST: &str = "TransformTwist";
pub const STRETCH: &str = "TransformStretch";
pub const MAELSTROM: &str = "TransformMaelstrom";
pub const SOFT_MOVE: &str = "TransformSoftMove";
pub const SET_POINTS: &str = "TransformSetPoints";
pub const PROJECT_CPLANE: &str = "TransformProjecttoCPlane";
pub const FLOW_CURVE: &str = "TransformFlowAlongCurve";
pub const FLOW_SURFACE: &str = "TransformFlowAlongSurface";
pub const SMART_FLOW: &str = "gvSmartFlow";
pub const SMART_FLOW_RIGID: &str = "gvSmartFlowRigid";
pub const SMART_FLOW_BREAK: &str = "gvSmartFlowBreak";
pub const SMART_FLOW_PULL: &str = "gvSmartFlowPullDownCurves";
pub const SMART_PATTERN: &str = "TransformSmartPattern";
pub const SPLOP: &str = "TransformSplop";
pub const CREATE_CAGE: &str = "TransformCageEditingCreateCage";
pub const CAGE_EDIT: &str = "TransformCageEditingCageEdit";
pub const ARRAY_CURVE: &str = "TransformArrayAlongCurve";
pub const ARRAY_SURFACE: &str = "TransformArrayAlongSurface";
pub const ARRAY_CURVE_SURFACE: &str = "TransformArrayAlongCurveonSurface";
pub const ORIENT_SURFACE: &str = "TransformOrientOnSurface";
pub const ORIENT_PERP: &str = "TransformOrientPerpendiculartoCurve";
pub const SOLID_POINTS: &str = "TransformSolidPtOn";

pub struct TransformTools;

impl Interactive for TransformTools {
    const SESSION_COMMANDS: &'static [&'static str] = &[
        NONUNIFORM,
        SCALE_PLANE,
        ORIENT2,
        ORIENT3,
        SHEAR,
        SYMMETRY,
        REMAP,
        MOVE_UVN,
        DOWN_FACING,
        BEND,
        TAPER,
        TWIST,
        STRETCH,
        MAELSTROM,
        SOFT_MOVE,
        SET_POINTS,
        PROJECT_CPLANE,
        FLOW_CURVE,
        FLOW_SURFACE,
        SMART_FLOW,
        SMART_FLOW_RIGID,
        SMART_FLOW_BREAK,
        SMART_FLOW_PULL,
        SMART_PATTERN,
        SPLOP,
        CREATE_CAGE,
        CAGE_EDIT,
        ARRAY_CURVE,
        ARRAY_SURFACE,
        ARRAY_CURVE_SURFACE,
        ORIENT_SURFACE,
        ORIENT_PERP,
        SOLID_POINTS,
    ];
    fn step(e: &Event) -> Result<Reply, String> {
        Ok(match e.command.as_str() {
            NONUNIFORM => nonuniform(e),
            SCALE_PLANE => scale_by_plane(e),
            ORIENT2 => orient2(e),
            ORIENT3 => orient3(e),
            SHEAR => shear(e),
            SYMMETRY => symmetry(e),
            REMAP => remap(e),
            MOVE_UVN => move_uvn(e),
            DOWN_FACING => down_facing(e),
            BEND => bend(e),
            TAPER => taper(e),
            TWIST => twist(e),
            STRETCH => stretch(e),
            MAELSTROM => maelstrom(e),
            SOFT_MOVE => soft_move(e),
            SET_POINTS => set_points(e),
            PROJECT_CPLANE => project_cplane(e),
            FLOW_CURVE => flow_along_curve(e),
            FLOW_SURFACE => flow_along_surface(e),
            SPLOP => splop(e),
            SMART_FLOW => smart_flow(e),
            SMART_FLOW_RIGID => smart_flow_rigid(e),
            SMART_FLOW_BREAK => smart_flow_break(e),
            SMART_FLOW_PULL => pull_down(e),
            SMART_PATTERN => array_along_curve(e, "Smart Pattern"),
            ARRAY_CURVE => array_along_curve(e, "Array Along Curve"),
            ARRAY_CURVE_SURFACE => array_curve_on_surface(e),
            ARRAY_SURFACE => array_along_surface(e),
            CREATE_CAGE => create_cage(e),
            CAGE_EDIT => cage_edit(e),
            ORIENT_SURFACE => orient_on_surface(e),
            ORIENT_PERP => orient_perpendicular(e),
            SOLID_POINTS => solid_points(e),
            other => return Err(format!("unknown command {other}")),
        })
    }
}

// ---- shared helpers --------------------------------------------------------------------------

fn center(b: [Vec3; 2]) -> Vec3 {
    scale(add(b[0], b[1]), 0.5)
}

/// One matrix applied to the selection (or to a copy of it).
fn finish_matrix(m: [f64; 16], copy: bool, msg: String) -> Result<Reply, String> {
    Ok(Reply::finish_transform(TransformOp {
        matrices: vec![m],
        keep_original: copy,
        per_object: Vec::new(),
    })
    .say(msg))
}

fn show_matrix(m: Option<[f64; 16]>) -> Show {
    Show {
        transforms: m.into_iter().collect(),
        ..Default::default()
    }
}

/// A deformation finished: the selected objects rebuilt.
fn finish_deform(e: &Event, label: &str, f: &dyn Fn(Vec3) -> Vec3) -> Result<Reply, String> {
    let (replace, skipped) = deform_selection(e, f);
    if replace.is_empty() {
        return Err(format!(
            "{label}: none of the selected objects can be deformed (solids from the kernel are not supported)"
        ));
    }
    let n = replace.len();
    let mut r = Reply::finish(Vec::new()).say(format!(
        "{label}: {n} objects deformed{}",
        if skipped > 0 {
            format!(" ({skipped} skipped)")
        } else {
            String::new()
        }
    ));
    r.replace = replace;
    Ok(r)
}

/// [`finish_deform`] onto a plane or a line: solids and surfaces that would lie folded over
/// themselves become the one flat face they cover, others the flat faces that are left of them.
fn finish_flat(e: &Event, label: &str, f: &dyn Fn(Vec3) -> Vec3) -> Result<Reply, String> {
    let mut r = finish_deform(e, label, f)?;
    let n = r.replace.len();
    r.replace = std::mem::take(&mut r.replace).into_iter()
        .filter_map(|x| {
            let before = e.selection.iter().find(|s| s.id == x.id).and_then(|s| s.exact.as_ref());
            let geo = match before.and_then(|g| om9_addon_geom::flatten::flattened(g, f)) {
                Some(faces) => Geo::Brep { faces, solid: false, display: None },
                None => om9_addon_geom::deform::pressed_flat(x.geo)?,
            };
            Some(Replacement { geo, id: x.id })
        })
        .collect();
    let gone = n - r.replace.len();
    if r.replace.is_empty() {
        return Err(format!("{label}: nothing would be left of the selected objects but lines"));
    }
    Ok(if gone > 0 { r.say(format!("{label}: {} objects flattened, {gone} would become lines and stay as they are", n - gone)) } else { r })
}

/// The deformed selection as preview wires (meshes and curves).
fn show_deform(e: &Event, f: &dyn Fn(Vec3) -> Vec3) -> Show {
    let mut geo = Vec::new();
    for s in e.selection.iter().take(50) {
        if let Some(g) = deformed_preview(s, f) {
            match g {
                Geo::Mesh {
                    vertices,
                    triangles,
                    ..
                } if triangles.len() > 20_000 => {
                    // Big meshes preview as their deformed box corners only.
                    let _ = (vertices, triangles);
                }
                g => geo.push(g),
            }
        }
    }
    Show {
        geo,
        ..Default::default()
    }
}

fn copy_flow(label: &str) -> Flow {
    Flow::new(label).toggle("Copy", false)
}

/// An event that sees only some of the selected objects.
fn only(e: &Event, keep: &[&Selected]) -> Event {
    let mut e2 = e.clone();
    e2.selection = keep.iter().map(|s| (*s).clone()).collect();
    e2
}

// ---- matrices --------------------------------------------------------------------------------

fn nonuniform(e: &Event) -> Reply {
    let flow = copy_flow("Scale Non-Uniform")
        .point("Origin point")
        .number("Scale factor in the CPlane x direction", 1.0)
        .number("Scale factor in the CPlane y direction", 1.0)
        .number("Scale factor in the CPlane normal direction", 1.0);
    let m = |c: &Collected| {
        Some(scale_about(
            c.p(0)?,
            &e.plane,
            [c.n(0)?, c.n(1).unwrap_or(1.0), c.n(2).unwrap_or(1.0)],
        ))
    };
    flow.step(e, &|c, _| show_matrix(m(c)), &|c| {
        let (x, y, z) = (c.n(0).unwrap(), c.n(1).unwrap(), c.n(2).unwrap());
        if x * y * z == 0.0 {
            return Err("a scale factor of 0 flattens the objects; use Project to CPlane".into());
        }
        finish_matrix(
            m(c).unwrap(),
            c.yes(&flow, "Copy"),
            format!("Scale Non-Uniform: {} × {} × {}", fmt(x), fmt(y), fmt(z)),
        )
    })
}

fn scale_by_plane(e: &Event) -> Reply {
    let flow = copy_flow("Scale by Plane")
        .point("Origin point")
        .number("Scale factor in the CPlane", 1.0);
    let m = |c: &Collected| {
        let f = c.n(0)?;
        Some(scale_about(c.p(0)?, &e.plane, [f, f, 1.0]))
    };
    flow.step(e, &|c, _| show_matrix(m(c)), &|c| {
        finish_matrix(
            m(c).ok_or("scale factor")?,
            c.yes(&flow, "Copy"),
            format!("Scale by Plane: {}", fmt(c.n(0).unwrap())),
        )
    })
}

/// Rotation taking unit direction `a` to `b` (about their common perpendicular).
fn align(a: Vec3, b: Vec3) -> [[f64; 3]; 3] {
    let (a, b) = (unit(a), unit(b));
    let v = cross(a, b);
    let c = dot(a, b);
    if norm(v) < 1e-12 {
        if c > 0.0 {
            return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        }
        // Opposite: half turn about any perpendicular.
        let p = unit(if a[0].abs() < 0.9 {
            cross(a, [1.0, 0.0, 0.0])
        } else {
            cross(a, [0.0, 1.0, 0.0])
        });
        return std::array::from_fn(|i| {
            std::array::from_fn(|j| 2.0 * p[i] * p[j] - if i == j { 1.0 } else { 0.0 })
        });
    }
    let k = 1.0 / (1.0 + c);
    let vx = [[0.0, -v[2], v[1]], [v[2], 0.0, -v[0]], [-v[1], v[0], 0.0]];
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let id = if i == j { 1.0 } else { 0.0 };
            let vx2: f64 = (0..3).map(|m| vx[i][m] * vx[m][j]).sum();
            id + vx[i][j] + vx2 * k
        })
    })
}

/// The matrix moving reference points onto target points: `p0 → t0`, `p1` toward `t1`
/// (scaled to match when `scaled`).
pub fn orient2_matrix(p0: Vec3, p1: Vec3, t0: Vec3, t1: Vec3, scaled: bool) -> Option<[f64; 16]> {
    let (a, b) = (sub(p1, p0), sub(t1, t0));
    if norm(a) < 1e-12 || norm(b) < 1e-12 {
        return None;
    }
    let s = if scaled { norm(b) / norm(a) } else { 1.0 };
    let r = align(a, b);
    let mut m = om9_addon_abi::session::IDENTITY;
    for i in 0..3 {
        for j in 0..3 {
            m[i * 4 + j] = r[i][j] * s;
        }
        m[i * 4 + 3] = t0[i] - (0..3).map(|j| r[i][j] * s * p0[j]).sum::<f64>();
    }
    Some(m)
}

fn orient2(e: &Event) -> Reply {
    let flow = copy_flow("Orient 2 Points")
        .toggle("Scale", false)
        .point("First reference point")
        .point("Second reference point")
        .point("First target point")
        .point("Second target point");
    let m = |c: &Collected, hover: Option<Vec3>| {
        let t1 = c.p(3).or(hover)?;
        orient2_matrix(c.p(0)?, c.p(1)?, c.p(2)?, t1, c.yes(&flow, "Scale"))
    };
    flow.step(e, &|c, h| show_matrix(m(c, h)), &|c| {
        finish_matrix(
            m(c, None).ok_or("the two points of a pair must differ")?,
            c.yes(&flow, "Copy"),
            "Orient 2 Points: done".into(),
        )
    })
}

fn three_point_frame(a: Vec3, b: Vec3, c: Vec3) -> Option<Frame> {
    let x = sub(b, a);
    let z = cross(x, sub(c, a));
    (norm(x) > 1e-12 && norm(z) > 1e-12).then(|| Frame::new(a, z, x))
}

fn orient3(e: &Event) -> Reply {
    let flow = copy_flow("Orient 3 Points")
        .toggle("Scale", false)
        .point("First reference point")
        .point("Second reference point")
        .point("Third reference point")
        .point("First target point")
        .point("Second target point")
        .point("Third target point");
    let m = |c: &Collected, hover: Option<Vec3>| {
        let f = three_point_frame(c.p(0)?, c.p(1)?, c.p(2)?)?;
        let t = three_point_frame(c.p(3)?, c.p(4)?, c.p(5).or(hover)?)?;
        let s = if c.yes(&flow, "Scale") {
            dist(c.p(3)?, c.p(4)?) / dist(c.p(0)?, c.p(1)?)
        } else {
            1.0
        };
        Some(frame_matrix(&f, &t, s))
    };
    flow.step(e, &|c, h| show_matrix(m(c, h)), &|c| {
        finish_matrix(
            m(c, None).ok_or("the three points must not lie on one line")?,
            c.yes(&flow, "Copy"),
            "Orient 3 Points: done".into(),
        )
    })
}

/// Shear in the CPlane: points move along `u` by tan(angle) × their distance along v.
pub fn shear_matrix(o: Vec3, reference: Vec3, angle: f64, normal: Vec3) -> Option<[f64; 16]> {
    let u = unit(sub(reference, o));
    if norm(sub(reference, o)) < 1e-12 {
        return None;
    }
    let v = unit(cross(normal, u));
    let k = angle.to_radians().tan();
    let mut m = om9_addon_abi::session::IDENTITY;
    for i in 0..3 {
        for j in 0..3 {
            m[i * 4 + j] += u[i] * k * v[j];
        }
        m[i * 4 + 3] = -(0..3).map(|j| u[i] * k * v[j] * o[j]).sum::<f64>();
    }
    Some(m)
}

fn shear(e: &Event) -> Reply {
    let flow = copy_flow("Shear")
        .point("Origin point")
        .point("Reference point (shear direction)")
        .number("Shear angle", 15.0);
    let m = |c: &Collected| shear_matrix(c.p(0)?, c.p(1)?, c.n(0)?, e.plane.normal());
    flow.step(e, &|c, _| show_matrix(m(c)), &|c| {
        if c.n(0).unwrap().abs() >= 89.0 {
            return Err("the shear angle must stay below 89°".into());
        }
        finish_matrix(
            m(c).ok_or("the reference point must differ from the origin")?,
            c.yes(&flow, "Copy"),
            format!("Shear: {}°", fmt(c.n(0).unwrap())),
        )
    })
}

fn move_uvn(e: &Event) -> Reply {
    let flow = copy_flow("Move UVN")
        .number("Distance along U (CPlane x)", 0.0)
        .number("Distance along V (CPlane y)", 0.0)
        .number("Distance along N (CPlane normal)", 0.0);
    let m = |c: &Collected| {
        let d = add(
            add(
                scale(e.plane.x, c.n(0)?),
                scale(e.plane.y, c.n(1).unwrap_or(0.0)),
            ),
            scale(e.plane.normal(), c.n(2).unwrap_or(0.0)),
        );
        Some(translation(d))
    };
    flow.step(e, &|c, _| show_matrix(m(c)), &|c| {
        finish_matrix(
            m(c).unwrap(),
            c.yes(&flow, "Copy"),
            format!(
                "Move UVN: {}, {}, {}",
                fmt(c.n(0).unwrap()),
                fmt(c.n(1).unwrap()),
                fmt(c.n(2).unwrap())
            ),
        )
    })
}

// ---- deformations ----------------------------------------------------------------------------

fn project_cplane(e: &Event) -> Reply {
    let f = |p: Vec3| {
        let l = e.plane.local(p);
        e.plane.at(l[0], l[1], 0.0)
    };
    if e.selection.is_empty() || !matches!(e.input, Input::Enter) {
        let r = Reply::ask(
            format!(
                "Project to CPlane: {} objects. Enter flattens them onto the CPlane",
                e.selection.len()
            ),
            json!({}),
        )
        .want(Want::Objects)
        .preview(show_deform(e, &f).geo);
        return if e.selection.is_empty() && matches!(e.input, Input::Enter) {
            r.refuse("Project to CPlane: nothing is selected")
        } else {
            r
        };
    }
    finish_flat(e, "Project to CPlane", &f).unwrap_or_else(|why| {
        Reply::ask("Project to CPlane: select objects", json!({}))
            .want(Want::Objects)
            .refuse(why)
    })
}

// ---- placements ------------------------------------------------------------------------------

/// An object drawn under a row-major 4×4 matrix (its mesh, else its curve points).
fn moved_preview(o: &Selected, m: &[f64; 16]) -> Option<Geo> {
    let t = |p: &Vec3| -> Vec3 {
        [
            m[0] * p[0] + m[1] * p[1] + m[2] * p[2] + m[3],
            m[4] * p[0] + m[5] * p[1] + m[6] * p[2] + m[7],
            m[8] * p[0] + m[9] * p[1] + m[10] * p[2] + m[11],
        ]
    };
    if let Some(mesh) = &o.mesh {
        return Some(Geo::Mesh {
            name: o.name.clone(),
            vertices: mesh.vertices.iter().map(t).collect(),
            triangles: mesh.triangles.clone(),
            meta: None,
            layer: None,
        });
    }
    (o.points.len() >= 2).then(|| Geo::Polyline {
        points: o.points.iter().map(t).collect(),
        closed: o.closed,
    })
}

// ---- cages -----------------------------------------------------------------------------------

/// The 8 corners of a box in CPlane coordinates (bottom 4 counter-clockwise, then top 4).
fn box_corners(e: &Event, lo: Vec3, hi: Vec3) -> [Vec3; 8] {
    let p = |x: f64, y: f64, z: f64| e.plane.at(x, y, z);
    [
        p(lo[0], lo[1], lo[2]),
        p(hi[0], lo[1], lo[2]),
        p(hi[0], hi[1], lo[2]),
        p(lo[0], hi[1], lo[2]),
        p(lo[0], lo[1], hi[2]),
        p(hi[0], lo[1], hi[2]),
        p(hi[0], hi[1], hi[2]),
        p(lo[0], hi[1], hi[2]),
    ]
}

fn create_cage(e: &Event) -> Reply {
    if e.selection.is_empty() || !matches!(e.input, Input::Enter) {
        let r = Reply::ask(
            format!(
                "Create Cage: {} objects. Enter creates a box cage around them",
                e.selection.len()
            ),
            json!({}),
        )
        .want(Want::Objects);
        return if e.selection.is_empty() && matches!(e.input, Input::Enter) {
            r.refuse("Create Cage: select the objects to cage")
        } else {
            r
        };
    }
    let objs: Vec<&Selected> = e.selection.iter().collect();
    // The box in CPlane coordinates, a little larger than the objects.
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    for s in &objs {
        for x in [s.bbox[0][0], s.bbox[1][0]] {
            for y in [s.bbox[0][1], s.bbox[1][1]] {
                for z in [s.bbox[0][2], s.bbox[1][2]] {
                    let l = e.plane.local([x, y, z]);
                    for i in 0..3 {
                        lo[i] = lo[i].min(l[i]);
                        hi[i] = hi[i].max(l[i]);
                    }
                }
            }
        }
    }
    let pad = 0.02 * dist(lo, hi).max(1.0);
    for i in 0..3 {
        lo[i] -= pad;
        hi[i] += pad;
    }
    let c = box_corners(e, lo, hi);
    let local = mesh::cuboid([0.0; 3], [1.0; 3]);
    // Same vertex order as `box_corners` (cuboid: bottom 0..3, top 4..7).
    let vertices: Vec<Vec3> = (0..8).map(|i| c[i]).collect();
    let record = json!({"om9_cage": {"corners": vertices}});
    let geo = Geo::Mesh {
        name: "Cage".into(),
        vertices,
        triangles: local.triangles,
        meta: Some(record),
        layer: None,
    };
    Reply::finish(vec![geo]).say(
        "Create Cage: move the cage's points (Edit Points), then run Cage Edit with the cage and the objects selected",
    )
}

/// Trilinear map from the original cage corners to the current ones.
pub fn cage_map(p: Vec3, original: &[Vec3; 8], current: &[Vec3; 8]) -> Vec3 {
    let o = original;
    let ex = sub(o[1], o[0]);
    let ey = sub(o[3], o[0]);
    let ez = sub(o[4], o[0]);
    let q = sub(p, o[0]);
    let (u, v, w) = (
        dot(q, ex) / dot(ex, ex),
        dot(q, ey) / dot(ey, ey),
        dot(q, ez) / dot(ez, ez),
    );
    let c = current;
    let lerp = |a: Vec3, b: Vec3, t: f64| add(a, scale(sub(b, a), t));
    let bottom = lerp(lerp(c[0], c[1], u), lerp(c[3], c[2], u), v);
    let top = lerp(lerp(c[4], c[5], u), lerp(c[7], c[6], u), v);
    lerp(bottom, top, w)
}

fn cage_edit(e: &Event) -> Reply {
    let find = || -> Result<([Vec3; 8], [Vec3; 8], &Selected, Vec<&Selected>), String> {
        let cage = e
            .selection
            .iter()
            .find(|s| s.gem.as_ref().is_some_and(|g| g.get("om9_cage").is_some()))
            .ok_or("Cage Edit: select a cage (from Create Cage) and the objects")?;
        let rec = &cage.gem.as_ref().unwrap()["om9_cage"]["corners"];
        let original: Vec<Vec3> = serde_json::from_value(rec.clone())
            .map_err(|_| "Cage Edit: the cage record is damaged")?;
        let current = cage
            .mesh
            .as_ref()
            .ok_or("Cage Edit: the cage has no points")?;
        if original.len() != 8 || current.vertices.len() != 8 {
            return Err("Cage Edit: the cage must keep its 8 points".into());
        }
        let objects: Vec<&Selected> = e.selection.iter().filter(|s| s.id != cage.id).collect();
        if objects.is_empty() {
            return Err("Cage Edit: select the objects as well as the cage".into());
        }
        Ok((
            std::array::from_fn(|i| original[i]),
            std::array::from_fn(|i| current.vertices[i]),
            cage,
            objects,
        ))
    };
    if !matches!(e.input, Input::Enter) {
        let prompt = match find() {
            Ok((_, _, _, objs)) => format!(
                "Cage Edit: {} objects follow the cage. Enter to apply",
                objs.len()
            ),
            Err(w) => w,
        };
        let mut r = Reply::ask(prompt, json!({})).want(Want::Objects);
        if let Ok((o, c, _, objs)) = find() {
            r.preview = show_deform(&only(e, &objs), &|p| cage_map(p, &o, &c)).geo;
        }
        return r;
    }
    match find() {
        Ok((o, c, _, objs)) => {
            finish_deform(&only(e, &objs), "Cage Edit", &|p| cage_map(p, &o, &c)).unwrap_or_else(
                |w| {
                    Reply::ask(
                        "Cage Edit: select the cage and the objects, Enter",
                        json!({}),
                    )
                    .want(Want::Objects)
                    .refuse(w)
                },
            )
        }
        Err(w) => Reply::ask(
            "Cage Edit: select the cage and the objects, Enter",
            json!({}),
        )
        .want(Want::Objects)
        .refuse(w),
    }
}

fn solid_points(e: &Event) -> Reply {
    om9_top11::edit_points(e, true, "Solid Points On")
}

#[cfg(test)]
mod tests;
