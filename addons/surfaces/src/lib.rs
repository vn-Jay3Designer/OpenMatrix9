// SPDX-License-Identifier: LGPL-2.1-or-later
//! The Matrix-style **Surface** menu for OM9. Results are NURBS surfaces (one tensor-product
//! patch each, fitted through computed rows of points) unless a command makes a mesh:
//! sweeps (1 rail, 2 rails, profile, four profiles, multi rail), loft, network, patch, edge
//! curves, planar curves, plane, revolve (exact) and rail revolve, extrude, blends, fillets
//! and chamfers (variable too), offsets, tween, merge, match, drape, heightfield, split,
//! extend, extrude normal to surface, unroll and smash, soft edit, cutting plane, seam,
//! tangent, rebuild, refit, shrink and untrim.
#![allow(clippy::too_many_arguments, clippy::type_complexity)]
mod relief;
mod texture;

use om9_addon_abi::session::{
    EdgeRound, Event, Geo, Input, Interactive, OptionToken, Replacement, Reply, Selected, SelectedMesh, SolidEdit, Vec3, Want, add,
    cross, dist, dot, fmt, norm, scale, sub, unit,
};
use om9_addon_geom::cmd::{Collected, Flow, Show};
use om9_addon_geom::fit::{grid, grid_mesh, surface_on_grid, surface_through};
use om9_addon_geom::mesh::{Frame, Mesh};
use om9_addon_geom::nurbs::{self, Srf};
use om9_addon_geom::path::{Path, Target};
use om9_addon_geom::exact::{self, Nc};
use om9_addon_geom::sweep;
use om9_addon_geom::{interpolate, section, shapes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::f64::consts::FRAC_PI_2;

pub const SWEEP1: &str = "SurfaceSweepSweep1Rail";
pub const SWEEP2: &str = "SurfaceSweepSweep2Rails";
pub const PROFILE_SWEEP: &str = "SurfaceSweepProfileSweep";
pub const PLANAR: &str = "SurfacePlanarCurves";
pub const PLANE: &str = "SurfacePlaneCornertoCorner";
pub const REBUILD: &str = "OthersSurfaceRebuild";
pub const BLEND: &str = "SurfaceBlendSurface";
pub const VAR_BLEND: &str = "SurfaceVariableFilletBlendChamferVariableBlendSurfaces";
pub const LOFT: &str = "SurfaceLoft";
pub const NETWORK: &str = "SurfaceCurveNetwork";
pub const SHRINK: &str = "SurfaceSurfaceEditToolsShrinkTrimmedSurface";
pub const PATCH: &str = "SurfacePatch";
pub const EDGE_CURVES: &str = "SurfaceEdgeCurves";
pub const UNTRIM: &str = "SurfaceSurfaceEditToolsUntrim";
pub const EXTRUDE_ALL: &str = "SurfaceGVDExtrudeAll";
pub const REVOLVE: &str = "SurfaceRevolve";
pub const RAIL_REVOLVE: &str = "SurfaceRailRevolve";
pub const FOUR_PROFILE_SWEEP: &str = "BuilderFourProfileSweep";
pub const MULTI_RAIL: &str = "SurfaceSweepSweepMultiRail";
pub const TWEEN: &str = "SurfaceTweenSurfaces";
pub const FILLET: &str = "SurfaceFilletSurfaces";
pub const VAR_FILLET: &str = "SurfaceVariableFilletBlendChamferVariableFilletSurfaces";
pub const CHAMFER: &str = "SurfaceChamferSurfaces";
pub const VAR_CHAMFER: &str = "SurfaceVariableFilletBlendChamferVariableChamferSurfaces";
pub const OFFSET: &str = "SurfaceOffsetSurface";
pub const VAR_OFFSET: &str = "SurfaceVariableOffsetSurface";
pub const MERGE: &str = "SurfaceSurfaceEditToolsMerge";
pub const MATCH: &str = "SurfaceSurfaceEditToolsMatch";
pub const DRAPE: &str = "SurfaceDrape";
pub const HEIGHTFIELD: &str = "SurfaceHeightfieldfromImage";
pub const SPLIT_ISO: &str = "SurfaceSurfaceEditToolsSplitatIsocurve";
pub const EXTEND: &str = "SurfaceExtendSurface";
pub const EXTRUDE_NORMAL: &str = "SurfaceExtrudeCurveNormalToSurface";
pub const UNROLL: &str = "SurfaceUnrollDevelopableSrf";
pub const SMASH: &str = "SurfaceSmash";
pub const SOFT_EDIT: &str = "SurfaceSurfaceEditToolsSoftEdit";
pub const CUTTING_PLANE: &str = "SurfacePlaneCuttingPlane";
pub const SEAM: &str = "SurfaceSurfaceEditToolsAdjustClosedSurfaceSeam";
pub const SET_TANGENT: &str = "SurfaceSurfaceEditToolsSetSurfaceTangent";
pub const REFIT: &str = "SurfaceSurfaceEditToolsRefittoTolerance";

mod interaction;
pub struct Surfaces;

impl Interactive for Surfaces {
    const SESSION_COMMANDS: &'static [&'static str] = &[
        SWEEP1,
        SWEEP2,
        PROFILE_SWEEP,
        PLANAR,
        PLANE,
        REBUILD,
        BLEND,
        VAR_BLEND,
        LOFT,
        NETWORK,
        SHRINK,
        PATCH,
        EDGE_CURVES,
        UNTRIM,
        EXTRUDE_ALL,
        REVOLVE,
        RAIL_REVOLVE,
        FOUR_PROFILE_SWEEP,
        MULTI_RAIL,
        TWEEN,
        FILLET,
        VAR_FILLET,
        CHAMFER,
        VAR_CHAMFER,
        OFFSET,
        VAR_OFFSET,
        MERGE,
        MATCH,
        DRAPE,
        HEIGHTFIELD,
        relief::EMBOSS,
        texture::TEXTURE,
        relief::MATRIX_ART,
        SPLIT_ISO,
        EXTEND,
        EXTRUDE_NORMAL,
        UNROLL,
        SMASH,
        SOFT_EDIT,
        CUTTING_PLANE,
        SEAM,
        SET_TANGENT,
        REFIT,
    ];
    fn step(e: &Event) -> Result<Reply, String> {
        // Pointer moves of commands whose preview does not follow the pointer reuse the
        // previous move's reply when nothing else changed (see `om9_addon_geom::memo`).
        if !e.settings.contains_key("_surface_grip") && STEADY_PREVIEW.contains(&e.command.as_str()) {
            return om9_addon_geom::memo::steady_hover(e, dispatch);
        }
        dispatch(e)
    }
}

// ---- shared ----------------------------------------------------------------------------------

/// Surface edges as curves (Rhino: "Select curves or surface edges"): a click on an
/// untrimmed surface near one of its edges stands for that edge — the exact isoparametric
/// curve — in the commands that take curves (Sweep1, Sweep2, Loft, NetworkSrf, EdgeSrf); on a
/// trimmed surface, the nearest trim edge; and edges of any B-Rep picked with Ctrl+Shift+click
/// arrive exactly (`Selected.sub`).
#[derive(Serialize, Deserialize, Default, Clone)]
struct EdgePicks {
    /// (surface id, the click) for each edge picked.
    #[serde(default)]
    picks: Vec<(String, Vec3)>,
    /// The selection seen last time (to tell which object the click just added).
    #[serde(default)]
    seen: Vec<String>,
    #[serde(default)]
    inner: Value,
}

fn with_surface_edges(e: &Event, inner: fn(&Event) -> Reply) -> Reply {
    let mut st: EdgePicks = if matches!(e.input, Input::Start) {
        EdgePicks::default()
    } else {
        serde_json::from_value(e.state.clone()).ok().filter(|x: &EdgePicks| x.inner != Value::Null || !x.picks.is_empty() || !x.seen.is_empty()).unwrap_or_else(|| EdgePicks { inner: e.state.clone(), ..Default::default() })
    };
    let is_surface = |s: &Selected| matches!(s.exact, Some(Geo::Surface { .. } | Geo::Trimmed { .. }));
    // A surface just added by a click: the click names its edge.
    if let (Input::Selection, Some(p)) = (&e.input, e.pick) {
        let new: Vec<&Selected> = e.selection.iter().filter(|s| !st.seen.contains(&s.id)).collect();
        if let [s] = new.as_slice() {
            if is_surface(s) {
                st.picks.push((s.id.clone(), p));
            }
        }
    }
    st.seen = e.selection.iter().map(|s| s.id.clone()).collect();
    // The selection the command sees: picked surfaces become their edge curves.
    let mut sel: Vec<Selected> = Vec::new();
    for s in &e.selection {
        // Edges picked with Ctrl+Shift+click (`brep_data`, any surface, polysurface or
        // solid): the object stands for those edges' exact curves.
        let picked: Vec<(usize, &Geo)> = s.sub.iter().filter_map(|p| Some((p.edge?, p.exact.as_ref()?))).collect();
        if !picked.is_empty() {
            sel.extend(picked.into_iter().map(|(k, g)| edge_selected(s, k, g.clone())));
            continue;
        }
        let edges: Vec<&Vec3> = st.picks.iter().filter(|(id, _)| id == &s.id).map(|(_, p)| p).collect();
        if !is_surface(s) || edges.is_empty() {
            sel.push(s.clone());
            continue;
        }
        // A trimmed surface (`brep_data`): its edges are the trim loops' curves — the one
        // nearest the click.
        if let Some(Geo::Trimmed { loops, .. }) = &s.exact {
            for (k, p) in edges.into_iter().enumerate() {
                let near = loops
                    .iter()
                    .flatten()
                    .map(|c| (nurbs::samples(c, 32).iter().map(|q| dist(*q, *p)).fold(f64::MAX, f64::min), c))
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((_, g)) = near {
                    sel.push(edge_selected(s, k, g.clone()));
                }
            }
            continue;
        }
        let Some(f) = Srf::of(s.exact.as_ref().unwrap()) else { continue };
        for (k, p) in edges.into_iter().enumerate() {
            let (dir, at) = nearest_edge(&f, *p);
            if let Some(c) = om9_addon_geom::surfedit::edge_curve(s.exact.as_ref().unwrap(), dir, at > 0.5) {
                sel.push(edge_selected(s, k, c.to_geo()));
            }
        }
    }
    let mut sub = e.clone();
    sub.selection = sel;
    sub.state = st.inner.clone();
    let mut r = inner(&sub);
    // Edges are not objects: never delete or replace them.
    r.delete.retain(|id| !id.contains("#edge"));
    r.replace.retain(|x| !x.id.contains("#edge"));
    if !r.done {
        st.inner = r.state.clone();
        r.state = serde_json::to_value(&st).unwrap_or(Value::Null);
        if let Some(grips) = st.inner.get("_handles") {
            r.state["_handles"] = grips.clone();
        }
    }
    r
}

/// An edge of surface `s` as a curve selection (`{id}#edge{k}`: never deleted or replaced).
fn edge_selected(s: &Selected, k: usize, g: Geo) -> Selected {
    let (points, closed) = match &g {
        Geo::Polyline { points, closed } => (points.clone(), *closed),
        _ => {
            let points = nurbs::samples(&g, 64);
            let closed = points.len() > 2 && dist(points[0], points[points.len() - 1]) < 1e-9;
            (points, closed)
        }
    };
    let lo = points.iter().fold([f64::MAX; 3], |a, q| [a[0].min(q[0]), a[1].min(q[1]), a[2].min(q[2])]);
    let hi = points.iter().fold([f64::MIN; 3], |a, q| [a[0].max(q[0]), a[1].max(q[1]), a[2].max(q[2])]);
    Selected { id: format!("{}#edge{k}", s.id), kind: "curve".into(), name: format!("{} edge", s.name), bbox: [lo, hi], points, closed, exact: Some(g), mesh: None, ..s.clone() }
}

fn curves(e: &Event) -> Vec<&Selected> {
    e.selection
        .iter()
        .filter(|s| s.kind == "curve" && s.points.len() >= 2)
        .collect()
}

fn nurbs_surfaces(e: &Event) -> Vec<(&Selected, Srf<'_>)> {
    e.selection
        .iter()
        .filter_map(|s| s.exact.as_ref().and_then(Srf::of).map(|f| (s, f)))
        .collect()
}

fn meshes(e: &Event) -> Vec<&Selected> {
    e.selection
        .iter()
        .filter(|s| {
            s.kind != "curve"
                && s.gem.is_none()
                && s.mesh.as_ref().is_some_and(|m| !m.triangles.is_empty())
        })
        .collect()
}

/// Dense samples of a curve (exact when known), without the closing point.
fn dense(s: &Selected) -> Vec<Vec3> {
    match &s.exact {
        Some(
            g @ (Geo::Line { .. }
            | Geo::Circle { .. }
            | Geo::Arc { .. }
            | Geo::Nurbs { .. }
            | Geo::Polyline { .. }),
        ) => {
            let mut p = nurbs::samples(g, 400);
            if s.closed && p.len() > 2 && dist(p[0], *p.last().unwrap()) < 1e-9 {
                p.pop();
            }
            p
        }
        _ => s.points.clone(),
    }
}

/// `n` points evenly by arc length (closed: `n` points round, the seam not repeated).
pub fn resample(points: &[Vec3], closed: bool, n: usize) -> Vec<Vec3> {
    let Some(p) = Path::new(points, closed) else {
        return points.to_vec();
    };
    let len = p.length();
    if closed {
        (0..n).map(|i| p.at(len * i as f64 / n as f64)).collect()
    } else {
        (0..n)
            .map(|i| p.at(len * i as f64 / (n - 1).max(1) as f64))
            .collect()
    }
}

/// Close rows of a closed direction by repeating the first point.
fn closed_rows(mut rows: Vec<Vec<Vec3>>, close_v: bool) -> Vec<Vec<Vec3>> {
    if close_v {
        for r in &mut rows {
            r.push(r[0]);
        }
    }
    rows
}

fn surface(rows: &[Vec<Vec3>]) -> Result<Geo, String> {
    surface_through(rows, [3, 3]).ok_or_else(|| "could not fit a surface".to_owned())
}

/// Create on Enter, preview before.
fn built(
    e: &Event,
    label: &str,
    ask: &str,
    make: impl FnOnce() -> Result<(Vec<Geo>, String), String>,
) -> Reply {
    match make() {
        Ok((geo, what)) if !geo.is_empty() => {
            if matches!(e.input, Input::Enter) {
                Reply::finish(geo).say(format!("{label}: {what}"))
            } else {
                Reply::ask(format!("{label}: {what}. Enter to create"), json!({}))
                    .want(Want::Objects)
                    .preview(geo)
            }
        }
        Ok((_, why)) | Err(why) => {
            let r = Reply::ask(format!("{label}: {ask}"), json!({})).want(Want::Objects);
            if matches!(e.input, Input::Enter) {
                r.refuse(format!("{label}: {why}"))
            } else {
                r
            }
        }
    }
}

/// [`built`] with Rhino's own selection prompt (EdgeSrf: no options, Enter creates).
fn built_rhino_prompt(
    e: &Event,
    label: &str,
    select: &str,
    make: impl FnOnce() -> Result<(Vec<Geo>, String), String>,
) -> Reply {
    let mut r = built(e, label, "", make);
    if !r.done && r.preview.is_empty() {
        r.prompt = if e.selection.is_empty() { select.to_owned() } else { format!("{select}. Press Enter when done") };
    }
    r
}

/// Rhino 5's way for commands with an options dialog (Loft, NetworkSrf, Patch): pick the
/// curves (no preview yet), Enter ends the picking and opens the options with the preview,
/// Enter (OK) creates. Selected before the command (Matrix way), the options open at once.
/// `select` is Rhino's selection prompt.
fn built_with_options(
    e: &Event,
    label: &str,
    select: &str,
    make: impl FnOnce() -> Result<(Vec<Geo>, String), String>,
) -> Reply {
    let in_options = e.state.get("stage").and_then(Value::as_str) == Some("options");
    let options = json!({ "stage": "options" });
    let picking = || {
        let prompt = if e.selection.is_empty() { select.to_owned() } else { format!("{select}. Press Enter when done") };
        // Rhino's geometry filter: these commands pick curves (and points), so a click where
        // a curve lies on a surface takes the curve without asking which object.
        let kinds: &[&str] = if e.command == PATCH { &["curve", "point", "mesh"] } else { &["curve", "point"] };
        Reply::ask(prompt, json!({})).want(Want::Objects).pick(kinds)
    };
    let to_options = match &e.input {
        Input::Start => !e.selection.is_empty(),
        Input::Enter => !in_options,
        _ => in_options,
    };
    // A one-shot call (Enter with no state, as TSClay's Loft makes) creates at once.
    let finishing = (in_options || e.state.is_null()) && matches!(e.input, Input::Enter);
    if !to_options && !finishing {
        return picking();
    }
    match make() {
        Ok((geo, what)) if !geo.is_empty() => {
            if finishing {
                Reply::finish(geo).say(format!("{label}: {what}"))
            } else {
                Reply::ask(format!("{label}: {what}. Press Enter to accept"), options)
                    .want(Want::Nothing)
                    .preview(geo)
            }
        }
        Ok((_, why)) | Err(why) => {
            // Back to picking, saying why (Rhino keeps the command running).
            let r = picking();
            if matches!(e.input, Input::Enter | Input::Start) && !(matches!(e.input, Input::Start) && e.selection.is_empty()) {
                r.refuse(format!("{label}: {why}"))
            } else {
                r
            }
        }
    }
}

fn replaced(
    e: &Event,
    label: &str,
    ask: &str,
    make: impl FnOnce() -> Result<(Vec<(String, Geo)>, Vec<Geo>, String), String>,
) -> Reply {
    match make() {
        Ok((items, extra, what)) if !items.is_empty() || !extra.is_empty() => {
            if matches!(e.input, Input::Enter) {
                let mut r = Reply::finish(extra).say(format!("{label}: {what}"));
                r.replace = items
                    .into_iter()
                    .map(|(id, geo)| Replacement { id, geo })
                    .collect();
                r
            } else {
                let mut preview: Vec<Geo> = items.into_iter().map(|x| x.1).collect();
                preview.extend(extra);
                Reply::ask(format!("{label}: {what}. Enter to apply"), json!({}))
                    .want(Want::Objects)
                    .preview(preview)
            }
        }
        Ok((_, _, why)) | Err(why) => {
            let r = Reply::ask(format!("{label}: {ask}"), json!({})).want(Want::Objects);
            if matches!(e.input, Input::Enter) {
                r.refuse(format!("{label}: {why}"))
            } else {
                r
            }
        }
    }
}

/// Signed area of a closed loop in a frame's y-z plane (the plane across a rail).
fn area_yz(p: &[Vec3]) -> f64 {
    let n = p.len();
    (0..n)
        .map(|i| p[i][1] * p[(i + 1) % n][2] - p[(i + 1) % n][1] * p[i][2])
        .sum::<f64>()
        / 2.0
}

/// Profiles brought to one point count, one winding and matching start points (closed), in
/// the local frames of the rail at their stations.
fn local_profiles(profiles: &[(&Selected, Frame)], n: usize) -> Vec<Vec<Vec3>> {
    let mut out: Vec<Vec<Vec3>> = Vec::new();
    for (p, f) in profiles {
        let closed = p.closed;
        let mut l: Vec<Vec3> = resample(&dense(p), closed, n)
            .iter()
            .map(|&q| f.local(q))
            .collect();
        if closed {
            if let Some(first) = out.first() {
                if (area_yz(&l) > 0.0) != (area_yz(first) > 0.0) {
                    l.reverse();
                }
                // Start where the first profile starts (by direction from its center).
                let c = |v: &[Vec3]| {
                    scale(
                        v.iter().fold([0.0; 3], |a, &q| add(a, q)),
                        1.0 / v.len() as f64,
                    )
                };
                let (c0, c1) = (c(first), c(&l));
                let d0 = unit(sub(first[0], c0));
                let k = (0..l.len())
                    .max_by(|&a, &b| {
                        dot(unit(sub(l[a], c1)), d0).total_cmp(&dot(unit(sub(l[b], c1)), d0))
                    })
                    .unwrap();
                l.rotate_left(k);
            }
        } else if let Some(first) = out.first()
            && dist(first[0], l[0]) > dist(first[0], *l.last().unwrap())
        {
            l.reverse();
        }
        out.push(l);
    }
    out
}

/// Blend local profiles placed at arc lengths `at` to the arc length `s` (wrapping when the
/// rail is closed of length `len`).
fn profile_at(locals: &[Vec<Vec3>], at: &[f64], s: f64, closed_len: Option<f64>) -> Vec<Vec3> {
    let k = locals.len();
    if k == 1 {
        return locals[0].clone();
    }
    let mut order: Vec<usize> = (0..k).collect();
    order.sort_by(|&a, &b| at[a].total_cmp(&at[b]));
    let (mut a, mut b, mut t) = (order[0], order[0], 0.0);
    let mut found = false;
    for w in order.windows(2) {
        if s >= at[w[0]] && s <= at[w[1]] {
            a = w[0];
            b = w[1];
            t = (s - at[a]) / (at[b] - at[a]).max(1e-12);
            found = true;
            break;
        }
    }
    if !found {
        let (first, last) = (order[0], order[k - 1]);
        match closed_len {
            Some(len) => {
                // Between the last and (wrapped) first profile.
                let span = len - at[last] + at[first];
                let d = if s > at[last] {
                    s - at[last]
                } else {
                    s + len - at[last]
                };
                a = last;
                b = first;
                t = d / span.max(1e-12);
            }
            None => {
                let i = if s < at[first] { first } else { last };
                return locals[i].clone();
            }
        }
    }
    let t = t * t * (3.0 - 2.0 * t);
    locals[a]
        .iter()
        .zip(&locals[b])
        .map(|(p, q)| add(*p, scale(sub(*q, *p), t)))
        .collect()
}

// ---- sweeps ----------------------------------------------------------------------------------

/// The rail is the longest selected curve (or the one named first); profiles are the rest.
fn rail_and_profiles<'a>(e: &'a Event) -> Result<(&'a Selected, Vec<&'a Selected>), String> {
    let cs = curves(e);
    if cs.len() < 2 {
        return Err("select the rail and at least one profile".into());
    }
    let len = |s: &Selected| Path::new(&s.points, s.closed).map_or(0.0, |p| p.length());
    let rail = *cs.iter().max_by(|a, b| len(a).total_cmp(&len(b))).unwrap();
    let others: Vec<&Selected> = cs.into_iter().filter(|c| c.id != rail.id).collect();
    // Profiles sit on the rail (Profile Placer puts their base on it, a tube profile surrounds
    // it). Other curves caught by a window selection - a gem layout circle, a guide - are not
    // profiles; when none is on the rail, every curve is used, as before.
    let touching: Vec<&Selected> = match Path::new(&rail.points, rail.closed) {
        Some(path) => others
            .iter()
            .copied()
            .filter(|c| {
                // On the rail: the profile's middle is no farther from the rail than the
                // profile is wide (a tube profile around the rail, a shank profile on it).
                let pts = dense(c);
                if pts.is_empty() {
                    return false;
                }
                let mid = scale(
                    pts.iter().fold([0.0; 3], |a, &q| add(a, q)),
                    1.0 / pts.len() as f64,
                );
                let radius = pts.iter().map(|&q| dist(q, mid)).fold(0.0, f64::max);
                dist(mid, path.at(path.closest(mid))) <= (0.75 * radius).max(0.5)
            })
            .collect(),
        None => Vec::new(),
    };
    Ok((
        rail,
        if touching.is_empty() {
            others
        } else {
            touching
        },
    ))
}

pub fn sweep_rows(
    rail_pts: &[Vec3],
    rail_closed: bool,
    profiles: &[&Selected],
    up: Option<Vec3>,
    stations: usize,
    n: usize,
) -> Option<Vec<Vec<Vec3>>> {
    let rail = Path::new(rail_pts, rail_closed)?;
    let len = rail.length();
    let at: Vec<f64> = profiles
        .iter()
        .map(|p| {
            let pts = dense(p);
            let c = scale(
                pts.iter().fold([0.0; 3], |a, &q| add(a, q)),
                1.0 / pts.len() as f64,
            );
            rail.closest(c)
        })
        .collect();
    let frames: Vec<(&Selected, Frame)> = profiles
        .iter()
        .zip(&at)
        .map(|(p, &s)| (*p, rail.frame(s, up)))
        .collect();
    let locals = local_profiles(&frames, n);
    let closed_profiles = profiles.iter().all(|p| p.closed);
    let count = if rail_closed { stations } else { stations + 1 };
    let mut rows: Vec<Vec<Vec3>> = (0..count)
        .map(|i| {
            let s = len * i as f64 / stations as f64;
            let f = rail.frame(s, up);
            profile_at(&locals, &at, s, rail_closed.then_some(len))
                .iter()
                .map(|&q| f.point(q))
                .collect()
        })
        .collect();
    if rail_closed {
        rows.push(rows[0].clone());
    }
    Some(closed_rows(rows, closed_profiles))
}

/// The exact curve of a selected curve, or one fitted through its samples.
fn nc_of(s: &Selected) -> Option<Nc> {
    if let Some(c) = exact_curve(s) {
        return Some(c);
    }
    let mut p = dense(s);
    if s.closed && p.len() > 2 && dist(p[0], *p.last()?) < 1e-9 {
        p.pop();
    }
    Nc::from_geo(&interpolate(&p, 3, s.closed)?)
}

fn sweep_style(name: &str) -> sweep::Style {
    match name.to_ascii_lowercase().as_str() {
        "roadliketop" | "roadlike_top" => sweep::Style::Roadlike([0.0, 0.0, 1.0]),
        "roadlikeright" | "roadlike_right" => sweep::Style::Roadlike([1.0, 0.0, 0.0]),
        "roadlikefront" | "roadlike_front" => sweep::Style::Roadlike([0.0, 1.0, 0.0]),
        _ => sweep::Style::Freeform,
    }
}

/// Sweep1 / Sweep2 command state: the rail(s), then the sections, then the options (Rhino 5
/// order).
#[derive(Serialize, Deserialize, Default, Clone)]
struct SweepState {
    #[serde(default)]
    seams: interaction::Seams,
    /// 0: select the rail(s); 1: select the sections; 2: options and preview.
    stage: u8,
    rails: Vec<String>,
    /// Section ids in pick order (curves and point objects).
    sections: Vec<String>,
    /// Point option: a point typed or clicked to start / end the sweep.
    point_start: Option<Vec3>,
    point_end: Option<Vec3>,
    /// Waiting for the Point option's point.
    want_point: bool,
    /// The options stage's own state (a [`Flow`]).
    flow: Value,
    /// Copies of the picked rails and sections: a pick stays valid when a later click
    /// replaces the selection or deselects it.
    #[serde(default)]
    kept: Vec<Selected>,
    /// Rhino's Add Slash: point pairs (rail A, rail B) that face each other on the surface.
    #[serde(default)]
    slashes: Vec<(Vec3, Vec3)>,
    /// Picking a slash: the points so far.
    #[serde(default)]
    slash_pick: Option<Vec<Vec3>>,
    /// The slash's first point is on the first rail.
    #[serde(default)]
    slash_first_on_a: bool,
}

/// Sweep1 from a rail and sections (point sections first or last).
fn sweep1_surface(
    e: &Event,
    manual: bool,
    rail: &Selected,
    sections: &[Nc],
    style: &str,
    closed: bool,
    global: bool,
    simplify: (&str, usize, f64, bool, bool),
) -> Result<(Geo, String), String> {
    let rail_nc = nc_of(rail).ok_or("the rail has no curve")?;
    let secs: Vec<Nc> = sections
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let point = c.points.iter().all(|p| dist(exact::euclid(*p), exact::euclid(c.points[0])) < 1e-12);
            // Rhino "Preserve first / last shape": that section is not rebuilt or refitted.
            let kept = (i == 0 && simplify.3) || (i + 1 == sections.len() && simplify.4);
            if point || kept { c.clone() } else { simplify_section(c.clone(), simplify.0, simplify.1, simplify.2) }
        })
        .collect();
    let o = sweep::Options {
        style: sweep_style(style),
        closed,
        global_blend: global,
        tol: e.number("sw_tolerance", 0.001).max(1e-6),
        ..Default::default()
    };
    let s = sweep::sweep1_with_seams(&rail_nc, &secs, &o, manual)?;
    let how = if s.exact {
        "exact".to_owned()
    } else {
        format!("within {} mm", fmt(o.tol))
    };
    Ok((s.geo(), how))
}

/// Sweep2 between two rails.
fn sweep2_surface(
    e: &Event,
    manual: bool,
    rails: [&Selected; 2],
    sections: &[Nc],
    closed: bool,
    maintain_height: bool,
    simplify: (&str, usize, f64, bool, bool),
    rebuild_rails: Option<usize>,
    slashes: &[(Vec3, Vec3)],
) -> Result<(Geo, String), String> {
    let ra = nc_of(rails[0]).ok_or("the rail has no curve")?;
    let rb = nc_of(rails[1]).ok_or("the rail has no curve")?;
    let secs: Vec<Nc> = sections
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let point = c.points.iter().all(|p| dist(exact::euclid(*p), exact::euclid(c.points[0])) < 1e-12);
            // Rhino "Preserve first / last shape": that section is not rebuilt or refitted.
            let kept = (i == 0 && simplify.3) || (i + 1 == sections.len() && simplify.4);
            if point || kept { c.clone() } else { simplify_section(c.clone(), simplify.0, simplify.1, simplify.2) }
        })
        .collect();
    let o = sweep::Options2 {
        closed,
        maintain_height,
        tol: e.number("sw_tolerance", 0.001).max(1e-6),
        rebuild_rails,
        slashes: slashes.to_vec(),
        ..Default::default()
    };
    let s = sweep::sweep2_with_seams(&ra, &rb, &secs, &o, manual)?;
    let size = format!("{} × {} control points", s.rows.len(), s.rows.first().map_or(0, Vec::len));
    Ok((s.geo(), format!("{size}, within {} mm", fmt(o.tol))))
}

fn sweep1(e: &Event) -> Reply {
    if e.command != SWEEP1 {
        return profile_sweep(e);
    }
    sweep_command(e, false)
}

fn sweep2(e: &Event) -> Reply {
    sweep_command(e, true)
}

/// Rhino 5 Sweep1 (`two` = false) and Sweep2: rail(s), cross sections (Point), Enter, options
/// with a preview, Enter.
fn sweep_command(e: &Event, two: bool) -> Reply {
    let label = if two { "Sweep 2 Rails" } else { "Sweep 1 Rail" };
    let need = if two { 2 } else { 1 };
    let mut st: SweepState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    // What was picked before, updated by the current selection.
    let mut known: Vec<Selected> = std::mem::take(&mut st.kept);
    known.retain(|k| !e.selection.iter().any(|s| s.id == k.id));
    known.extend(e.selection.iter().cloned());
    let by_id = |id: &str| known.iter().find(|s| s.id == id);
    let is_section = |s: &Selected| (s.kind == "curve" && s.points.len() >= 2) || (s.kind == "point" && !s.points.is_empty());
    let save = |st: &SweepState| {
        let mut st = st.clone();
        st.kept = known
            .iter()
            .filter(|s| st.rails.contains(&s.id) || st.sections.contains(&s.id))
            .cloned()
            .collect();
        serde_json::to_value(st).unwrap_or(Value::Null)
    };
    let rail_prompt = |have: usize| match (two, have) {
        (false, _) => "Select rail",
        (true, 0) => "Select first rail",
        (true, _) => "Select second rail",
    };
    // Start with curves already selected (Matrix users window-select the rails and the
    // profiles): the longest curve(s) are the rails, the rest the sections in pick order.
    // (A one-shot call - Enter with no state, as SubD's sweep makes - works the same.)
    if matches!(e.input, Input::Start) || e.state.is_null() {
        st = SweepState::default();
        let cs = curves(e);
        if cs.len() > need {
            let rails: Vec<&Selected> = if two {
                let len = |s: &Selected| Path::new(&s.points, s.closed).map_or(0.0, |p| p.length());
                let mut by_len = cs.clone();
                by_len.sort_by(|a, b| len(b).total_cmp(&len(a)));
                by_len[..2].to_vec()
            } else {
                rail_and_profiles(e).map(|(r, _)| vec![r]).unwrap_or_default()
            };
            if rails.len() == need {
                st.rails = rails.iter().map(|r| r.id.clone()).collect();
                let profiles: Vec<String> = if two {
                    cs.iter().filter(|c| !st.rails.contains(&c.id)).map(|c| c.id.clone()).collect()
                } else {
                    rail_and_profiles(e).map(|(_, p)| p.iter().map(|c| c.id.clone()).collect()).unwrap_or_default()
                };
                st.sections = profiles;
                // Points selected too are point sections.
                st.sections.extend(e.selection.iter().filter(|s| s.kind == "point").map(|s| s.id.clone()));
                st.stage = 2;
            }
        } else {
            st.rails = cs.iter().map(|c| c.id.clone()).collect();
            st.stage = u8::from(st.rails.len() == need);
        }
    }
    if st.stage == 0 {
        for c in curves(e) {
            if st.rails.len() < need && !st.rails.contains(&c.id) {
                st.rails.push(c.id.clone());
            }
        }
        if st.rails.len() == need {
            st.stage = 1;
        } else {
            let r = Reply::ask(rail_prompt(st.rails.len()), save(&st)).want(Want::Objects);
            return if matches!(e.input, Input::Enter) { r.refuse(format!("{label}: select the rail")) } else { r };
        }
    }
    let rails: Vec<Selected> = st.rails.iter().filter_map(|id| by_id(id).cloned()).collect();
    if rails.len() != need {
        return Reply::ask(rail_prompt(0), save(&SweepState::default()))
            .want(Want::Objects)
            .refuse(format!("{label}: the rail is no longer selected"));
    }
    let mut entering = false;
    if st.stage == 1 {
        // Sections: everything picked after the rail, in order.
        for s in e.selection.iter().filter(|s| !st.rails.contains(&s.id) && is_section(s)) {
            if !st.sections.contains(&s.id) {
                st.sections.push(s.id.clone());
            }
        }
        st.sections.retain(|id| by_id(id).is_some());
        let mut error = None;
        match &e.input {
            Input::Option { name, .. } if name.eq_ignore_ascii_case("Point") => st.want_point = true,
            Input::Point { point } if st.want_point => {
                if st.sections.is_empty() && st.point_start.is_none() {
                    st.point_start = Some(*point);
                } else {
                    st.point_end = Some(*point);
                }
                st.want_point = false;
            }
            Input::Text { text } if st.want_point => match om9_addon_abi::session::parse_point(text, &e.plane, None) {
                Some(p) => {
                    if st.sections.is_empty() && st.point_start.is_none() {
                        st.point_start = Some(p);
                    } else {
                        st.point_end = Some(p);
                    }
                    st.want_point = false;
                }
                None => error = Some(format!("{text}: type a point (x,y,z)")),
            },
            Input::Enter if st.want_point => st.want_point = false,
            Input::Enter => {
                if st.sections.is_empty() {
                    error = Some(format!("{label}: select the cross section curves"));
                } else {
                    st.stage = 2;
                }
            }
            _ => {}
        }
        if st.stage == 1 {
            let r = if st.want_point {
                Reply::ask("Point to start or end the sweep", save(&st)).want(Want::Point)
            } else {
                let n = st.sections.len() + usize::from(st.point_start.is_some()) + usize::from(st.point_end.is_some());
                let prompt = if n == 0 {
                    "Select cross section curves".to_owned()
                } else {
                    format!("Select cross section curves ({n} selected). Press Enter when done")
                };
                Reply::ask(prompt, save(&st)).want(Want::Objects).with_options(vec![OptionToken::action("Point")])
            };
            return match error {
                Some(why) => r.refuse(why),
                None => r,
            };
        }
        // Into the options: start them fresh (this Enter only ended the selection).
        st.flow = Value::Null;
        entering = true;
    }
    // Stage 2: the sections, then options with a live preview; Enter creates.
    let mut picked: Vec<Nc> = Vec::new();
    if let Some(p) = st.point_start {
        picked.push(exact::point_curve(p));
    }
    for id in &st.sections {
        let Some(s) = by_id(id) else { continue };
        if s.kind == "point" {
            picked.push(exact::point_curve(s.points[0]));
        } else if let Some(c) = nc_of(s) {
            picked.push(c);
        }
    }
    if let Some(p) = st.point_end {
        picked.push(exact::point_curve(p));
    }
    // Rhino's Add Slash: a point on the first rail, then one on the second, that the surface
    // makes face each other (the isocurve runs from one to the other).
    let mut refresh = false;
    if two && st.stage == 2 {
        const SLASH: [&str; 2] = ["Slash point on a rail", "Slash point on the other rail"];
        if let Input::Option { name, .. } = &e.input
            && name.eq_ignore_ascii_case("AddSlash")
        {
            st.slash_pick = Some(Vec::new());
            return Reply::ask(SLASH[0], save(&st)).want(Want::Point);
        }
        if let Input::Option { name, .. } = &e.input
            && name.eq_ignore_ascii_case("RemoveSlashes")
        {
            st.slashes.clear();
            refresh = true;
        }
        if let Some(mut got) = st.slash_pick.clone() {
            match &e.input {
                Input::Point { point } => {
                    // Each point goes onto the nearer rail (either rail first); the pair is
                    // kept in the rails' order.
                    let on: Vec<(f64, Vec3)> = rails
                        .iter()
                        .map(|r| nc_of(r).map_or((f64::MAX, *point), |c| {
                            let q = c.eval(c.closest(*point));
                            (dist(q, *point), q)
                        }))
                        .collect();
                    let first_rail = on[0].0 <= on[1].0;
                    let other_rail_wanted = got.len() == 1;
                    let p = if other_rail_wanted {
                        // The second point goes on the rail the first one is not on.
                        let first_on_a = st.slash_first_on_a;
                        if first_on_a { on[1].1 } else { on[0].1 }
                    } else {
                        st.slash_first_on_a = first_rail;
                        if first_rail { on[0].1 } else { on[1].1 }
                    };
                    got.push(p);
                    if got.len() == 2 {
                        let pair = if st.slash_first_on_a { (got[0], got[1]) } else { (got[1], got[0]) };
                        st.slashes.push(pair);
                        st.slash_pick = None;
                        refresh = true;
                    } else {
                        st.slash_pick = Some(got);
                        return Reply::ask(SLASH[1], save(&st)).want(Want::Point).rubber(Some(p));
                    }
                }
                Input::Enter => {
                    st.slash_pick = None;
                    refresh = true;
                }
                _ => {
                    let r = Reply::ask(SLASH[got.len().min(1)], save(&st)).want(Want::Point);
                    return match got.last() {
                        Some(p) => r.rubber(Some(*p)),
                        None => r,
                    };
                }
            }
        }
    }
    let interactive = e.flag("_surface_interactive", false);
    if interactive && st.seams.update(e, &mut picked) { refresh = true; }
    let slashes = st.slashes.clone();
    let rails_closed = rails.iter().all(|r| r.closed);
    let simplify_key = if two { "sw2" } else { "sw1" };
    let mut flow = Flow::new(label)
        .no_selection()
        .plain()
        .confirm("Press Enter to create the sweep, or change an option");
    // Rhino users rebuild the rails (same point count, even spacing) so the isocurves run
    // straight across: offered here, starting from the rail with more points.
    let rail_points = rails
        .iter()
        .filter_map(nc_of)
        .map(|c| c.points.len())
        .max()
        .unwrap_or(4)
        .max(4);
    if two {
        flow = flow
            .toggle("MaintainHeight", e.flag("sw2_maintain_height", false))
            .toggle("RebuildRails", false)
            .num("RailPoints", rail_points as f64);
    } else {
        flow = flow.choice(
            "Style",
            &["Freeform", "RoadlikeTop", "RoadlikeRight", "RoadlikeFront"],
            match e.text("sw1_style", "freeform") {
                "roadlike_top" => "RoadlikeTop",
                "roadlike_right" => "RoadlikeRight",
                "roadlike_front" => "RoadlikeFront",
                _ => "Freeform",
            },
        );
    }
    if rails_closed && picked.len() >= 2 {
        flow = flow.toggle("Closed", e.flag(&format!("{simplify_key}_closed"), false));
    }
    if !two {
        flow = flow.toggle("GlobalBlend", e.flag("sw1_global_blend", false));
    }
    let flow = flow
        .choice(
            "Simplify",
            &["None", "Rebuild", "Refit"],
            match e.text(&format!("{simplify_key}_simplify"), "none") {
                "rebuild" => "Rebuild",
                "refit" => "Refit",
                _ => "None",
            },
        )
        .num("RebuildPoints", e.number(&format!("{simplify_key}_rebuild_points"), 10.0))
        .num("RefitTolerance", e.number(&format!("{simplify_key}_refit_tolerance"), 0.01))
        .toggle("PreserveFirstShape", false)
        .toggle("PreserveLastShape", false)
        .toggle("Preview", true);
    let make = |c: &Collected| -> Result<(Geo, String), String> {
        let simplify = c.opt(&flow, "Simplify").to_ascii_lowercase();
        let simplify = (
            simplify.as_str(),
            c.num(&flow, "RebuildPoints").round().max(4.0) as usize,
            c.num(&flow, "RefitTolerance").max(1e-6),
            c.yes(&flow, "PreserveFirstShape"),
            c.yes(&flow, "PreserveLastShape"),
        );
        let closed = rails_closed && picked.len() >= 2 && c.yes(&flow, "Closed");
        if two {
            let rebuild = c.yes(&flow, "RebuildRails").then(|| c.num(&flow, "RailPoints").round().max(4.0) as usize);
            sweep2_surface(e, st.seams.manual(), [&rails[0], &rails[1]], &picked, closed, c.yes(&flow, "MaintainHeight"), simplify, rebuild, &slashes)
        } else {
            sweep1_surface(e, st.seams.manual(), &rails[0], &picked, c.opt(&flow, "Style"), closed, c.yes(&flow, "GlobalBlend"), simplify)
        }
    };
    let mut sub = e.clone();
    sub.state = st.flow.clone();
    if entering || refresh || matches!(sub.input, Input::Selection) {
        sub.input = Input::Hover { point: [0.0; 3] };
    }
    let failed = std::cell::RefCell::new(None);
    let mut r = flow.step(
        &sub,
        &|c, _| match make(c) {
            Ok(g) => Show { geo: vec![g.0], ..Default::default() },
            Err(why) => {
                *failed.borrow_mut() = Some(why);
                Show::default()
            }
        },
        &|c| {
            let (g, what) = make(c)?;
            let open = if rails_closed && picked.len() >= 2 && !c.yes(&flow, "Closed") {
                "; it ends at the last section, Closed=Yes goes all the way round"
            } else {
                ""
            };
            Ok(Reply::finish(vec![g]).say(format!("{label}: {} sections, {what}{open}", picked.len())))
        },
    );
    if !r.done {
        // The window's groups, as in Rhino's "Sweep 2 Rails Options" / "Sweep 1 Rail Options"
        // (the rail group first here).
        let groups: &[(&str, &str)] = if two {
            &[
                ("Rail curve options", "RebuildRails,RailPoints,Closed,AddSlash,RemoveSlashes"),
                ("Cross-section curve options", "Simplify,PreserveFirstShape,PreserveLastShape,MaintainHeight"),
            ]
        } else {
            &[
                ("Sweep options", "Style,Closed,GlobalBlend"),
                ("Cross-section curve options", "Simplify,PreserveFirstShape,PreserveLastShape"),
            ]
        };
        for (title, names) in groups {
            r.notes.push(("@group".into(), format!("{title}|{names}")));
        }
        // Greyed out as in Rhino: the shapes to preserve only when sections are simplified,
        // the rail point count only when the rails are rebuilt.
        r.notes.push(("@when".into(), "PreserveFirstShape|Simplify=Rebuild,Refit".into()));
        r.notes.push(("@when".into(), "PreserveLastShape|Simplify=Rebuild,Refit".into()));
        r.notes.push(("@when".into(), "RailPoints|RebuildRails=Yes".into()));
        if two {
            r.options.push(OptionToken::action("AddSlash"));
            if !slashes.is_empty() {
                r.options.push(OptionToken::action("RemoveSlashes"));
                r.notes.push(("AddSlash".into(), format!("({})", slashes.len())));
                // Show the slashes.
                r.preview.extend(slashes.iter().map(|(a, b)| Geo::Line { start: *a, end: *b }));
            }
        }
        st.flow = r.state.clone();
        r.state = save(&st);
        if interactive { st.seams.show(&mut r, &picked); }
        let why = failed.borrow_mut().take();
        if let (None, Some(why)) = (&r.error, why) {
            r = r.refuse(format!("{label}: {why}"));
        }
    }
    r
}

/// Profile Sweep and Four Profile Sweep (Matrix builders): the ring rail and its profiles
/// selected together, always all the way round a closed rail.
fn profile_sweep(e: &Event) -> Reply {
    let label = match e.command.as_str() {
        PROFILE_SWEEP => "Profile Sweep",
        _ => "Four Profile Sweep",
    };
    built(e, label, "select the rail and the profiles, Enter", || {
        let (rail, profiles) = rail_and_profiles(e)?;
        if e.command == FOUR_PROFILE_SWEEP && profiles.len() != 4 {
            return Err("select the ring rail and four profiles".into());
        }
        let secs: Vec<Nc> = profiles.iter().filter_map(|p| nc_of(p)).collect();
        if secs.len() != profiles.len() {
            return Err("a profile has no curve".into());
        }
        let (g, what) = sweep1_surface(
            e,
            false,
            rail,
            &secs,
            e.text("sw1_style", "freeform"),
            rail.closed,
            e.flag("sw1_global_blend", false),
            ("none", 10, 0.01, false, false),
        )?;
        Ok((vec![g], format!("{} profiles along the rail, {what}", secs.len())))
    })
}

/// Sweep Multi command state: the rails, then the profiles (Matrix order).
#[derive(Serialize, Deserialize, Default, Clone)]
struct MultiState {
    /// 0: select the rails; 1: select the profiles.
    stage: u8,
    rails: Vec<String>,
    profiles: Vec<String>,
    /// Copies of the picked curves: a pick stays valid when a later click replaces the selection.
    kept: Vec<Selected>,
}

/// Rails and profiles selected together: the rails are the two to four long curves, the profiles
/// the two or more clearly shorter ones.
fn multi_split(cs: &[&Selected]) -> Option<(Vec<String>, Vec<String>)> {
    let len = |s: &Selected| Path::new(&s.points, s.closed).map_or(0.0, |p| p.length());
    let mut by: Vec<(f64, &str)> = cs.iter().map(|c| (len(c), c.id.as_str())).collect();
    by.sort_by(|a, b| b.0.total_cmp(&a.0));
    let step = |r: usize| by[r - 1].0 / by[r].0.max(1e-9);
    let r = (1..=4).filter(|r| r + 2 <= by.len()).max_by(|a, b| step(*a).total_cmp(&step(*b)))?;
    let rails: Vec<&str> = by[..r].iter().map(|x| x.1).collect();
    (r >= 2 && step(r) > 1.3).then(|| {
        cs.iter().map(|c| c.id.clone()).partition(|id| rails.contains(&id.as_str()))
    })
}

fn multi_rail(e: &Event) -> Reply {
    const LABEL: &str = "Sweep Multi";
    let mut st: MultiState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    let starting = matches!(e.input, Input::Start) || e.state.is_null();
    let mut known: Vec<Selected> = std::mem::take(&mut st.kept);
    known.retain(|k| !e.selection.iter().any(|s| s.id == k.id));
    known.extend(curves(e).into_iter().cloned());
    let cs = curves(e);
    if starting {
        st = MultiState::default();
        if let Some((rails, profiles)) = multi_split(&cs) {
            st = MultiState { stage: 1, rails, profiles, kept: Vec::new() };
        } else if cs.len() <= 4 {
            st.rails = cs.iter().map(|c| c.id.clone()).collect();
        }
    }
    let list = if st.stage == 0 { &mut st.rails } else { &mut st.profiles };
    if matches!(e.input, Input::Selection) {
        list.extend(cs.iter().map(|c| c.id.clone()));
    }
    if st.stage == 1 {
        let rails = st.rails.clone();
        st.profiles.retain(|id| !rails.contains(id));
    }
    for list in [&mut st.rails, &mut st.profiles] {
        let mut seen = std::collections::HashSet::new();
        list.retain(|id| known.iter().any(|k| k.id == *id) && seen.insert(id.clone()));
    }
    let nets = |ids: &[String]| -> Vec<Nc> {
        ids.iter().filter_map(|id| known.iter().find(|k| k.id == *id)).filter_map(nc_of).collect()
    };
    let tol = e.number("sw_tolerance", 0.001).max(1e-6);
    let make = |st: &MultiState| -> Result<Geo, String> {
        let rails = nets(&st.rails);
        if st.profiles.is_empty() && rails.len() >= 3 {
            return sweep::multi_rail(&rails, e.flag("smr_closed", true), tol).map(|s| s.geo());
        }
        sweep::sweep_multi(&rails, &nets(&st.profiles), tol).map(|s| s.geo())
    };
    let mut error = None;
    if matches!(e.input, Input::Enter) {
        if st.stage == 0 {
            if st.rails.len() < 2 {
                error = Some("select two, three or four rails".to_owned());
            } else {
                st.stage = 1;
            }
        } else {
            match make(&st) {
                Ok(g) => {
                    let what = if st.profiles.is_empty() { "a section through the rails".to_owned() } else { format!("{} profiles", st.profiles.len()) };
                    return Reply::finish(vec![g]).say(format!("{LABEL}: {} rails, {what}, within {} mm", st.rails.len(), fmt(tol)));
                }
                Err(why) => error = Some(why),
            }
        }
    }
    let (rails, profiles) = (st.rails.len(), st.profiles.len());
    let prompt = match (st.stage, rails, profiles) {
        (0, 0, _) => "Select the rail curves (2, 3 or 4)".to_owned(),
        (0, n, _) => format!("Select the rail curves ({n} selected). Press Enter when done"),
        (_, 0..=2, 0) => "Select the profiles (2 or more)".to_owned(),
        (_, _, 0) => "Select the profiles (2 or more), or press Enter for a section through the rails".to_owned(),
        (_, _, n) => format!("Select the profiles ({n} selected). Press Enter when done"),
    };
    let shown = (st.stage == 1 && profiles >= 2).then(|| make(&st));
    st.kept = known.into_iter().filter(|k| st.rails.contains(&k.id) || st.profiles.contains(&k.id)).collect();
    let mut r = Reply::ask(prompt, serde_json::to_value(&st).unwrap_or(Value::Null)).want(Want::Objects);
    match shown {
        Some(Ok(g)) => r = r.preview(vec![g]),
        Some(Err(why)) => { error.get_or_insert(why); }
        None => {}
    }
    match error {
        Some(why) => r.refuse(format!("{LABEL}: {why}")),
        None => r,
    }
}

/// The exact NURBS of a picked curve, running the way its samples (`points`) run (the
/// host's exact form does not carry a reversed flag).
fn exact_curve(s: &Selected) -> Option<Nc> {
    let c = Nc::from_geo(s.exact.as_ref()?)?;
    let n = s.points.len();
    if n < 10 {
        return Some(c);
    }
    let (a, b) = (c.closest(s.points[n / 10]), c.closest(s.points[n / 5]));
    Some(if b < a { c.reversed() } else { c })
}

/// Rhino 5 Loft from the exact section curves: they are aligned (direction, and the seams
/// of closed sections), made compatible (same degree and knots, shapes unchanged) and
/// interpolated pole by pole across, so every section lies exactly on the surface (except
/// Loose, which uses the sections' poles as its own). `None` when a section has no exact
/// form (the sampled loft is used then).
/// Rhino's Loft "Simplify": Rebuild (N control points through the section) or Refit (fewest
/// points within `tol`); `none` keeps the exact section.
fn simplify_section(c: Nc, how: &str, points: usize, tol: f64) -> Nc {
    let closed = c.closed(1e-9);
    let fit = |n: usize| -> Option<Nc> {
        let n = n.max(4);
        // A closed section repeats its start at the end (interpolate closes it).
        let step = if closed { n as f64 } else { (n - 1) as f64 };
        let pts: Vec<Vec3> = (0..n).map(|i| c.eval(i as f64 / step)).collect();
        Nc::from_geo(&interpolate(&pts, 3, closed)?)
    };
    match how {
        "rebuild" => fit(points).unwrap_or(c),
        "refit" => {
            let mut n = 8;
            while n <= 4096 {
                if let Some(f) = fit(n) {
                    let worst = (0..=400)
                        .map(|i| {
                            let p = c.eval(i as f64 / 400.0);
                            dist(p, f.eval(f.closest(p)))
                        })
                        .fold(0.0, f64::max);
                    if worst <= tol {
                        return f;
                    }
                }
                n *= 2;
            }
            c
        }
        _ => c,
    }
}

fn loft_exact(e: &Event, cs: &[&Selected], kind: &str, closed_loft: bool) -> Option<Result<Geo, String>> {
    // Sections in pick order; a point may start or end the loft (Rhino's Point option).
    let simplify = e.text("loft_simplify", "none");
    let rebuild_points = e.number("loft_rebuild_points", 10.0).round().max(4.0) as usize;
    let refit_tol = e.number("loft_refit_tolerance", 0.01).max(1e-6);
    let mut secs: Vec<Nc> = cs
        .iter()
        .map(|s| {
            if s.kind == "point" {
                Some(exact::point_curve(s.points[0]))
            } else {
                exact_curve(s).map(|c| simplify_section(c, simplify, rebuild_points, refit_tol))
            }
        })
        .collect::<Option<_>>()?;
    let is_point: Vec<bool> = cs.iter().map(|s| s.kind == "point").collect();
    if is_point.iter().enumerate().any(|(i, p)| *p && i != 0 && i + 1 != is_point.len()) {
        return Some(Err("a point can only start or end the loft".into()));
    }
    let curves_only: Vec<&Nc> = secs.iter().zip(&is_point).filter(|(_, p)| !**p).map(|(c, _)| c).collect();
    let closed = curves_only.iter().all(|c| c.closed(1e-6));
    if !closed && curves_only.iter().any(|c| c.closed(1e-6)) {
        return Some(Err("the sections must be all closed or all open".into()));
    }
    if closed_loft && secs.len() < 3 {
        return Some(Err("a closed loft needs three or more sections".into()));
    }
    if e.text("loft_seams", "automatic") != "natural" {
        exact::align_sections(&mut secs, closed);
    }
    exact::make_compatible(&mut secs);
    let along = (secs[0].degree, secs[0].knots.clone());
    let across = if kind == "loose" {
        exact::loose_across(&secs, closed_loft)
    } else {
        let params = match kind {
            // Open: m values over [0, 1]; closed: m + 1 (the first section again at 1).
            "uniform" => {
                let m = secs.len();
                let (count, step) = if closed_loft { (m + 1, m) } else { (m, m - 1) };
                (0..count).map(|i| i as f64 / step as f64).collect()
            }
            "tight" => exact::section_params(&secs, true, closed_loft),
            _ => exact::section_params(&secs, false, closed_loft),
        };
        let q = if kind == "straight" { 1 } else { 3 };
        exact::interpolate_across(&secs, &params, q, closed_loft)
            .map(|(rows, knots)| (rows, knots, if kind == "straight" { 1 } else { 3.min(secs.len() - 1) }))
    };
    let Some((rows, knots, q)) = across else {
        return Some(Err("could not fit the loft".into()));
    };
    Some(Ok(exact::surface(&rows, [q, along.0], [knots, along.1])))
}

/// Loft sections taken in an order that folds back on itself (curves selected all at once,
/// e.g. by a window or SelCrv, arrive in no particular order) are put in order along the
/// line through the two sections farthest apart, as Rhino sorts preselected loft curves.
/// An order that already runs along that line (picked one by one) is kept.
fn loft_in_order(e: &Event) -> std::borrow::Cow<'_, Event> {
    let is_section = |s: &Selected| (s.kind == "curve" && s.points.len() >= 2) || (s.kind == "point" && !s.points.is_empty());
    let idx: Vec<usize> = (0..e.selection.len()).filter(|&i| is_section(&e.selection[i])).collect();
    if idx.len() < 3 || e.flag("loft_closed", false) {
        return std::borrow::Cow::Borrowed(e);
    }
    let center = |s: &Selected| {
        let n = s.points.len() as f64;
        s.points.iter().fold([0.0; 3], |a, p| add(a, scale(*p, 1.0 / n)))
    };
    let c: Vec<Vec3> = idx.iter().map(|&i| center(&e.selection[i])).collect();
    let path = |order: &[usize]| order.windows(2).map(|w| dist(c[w[0]], c[w[1]])).sum::<f64>();
    let (mut a, mut b, mut far) = (0, 0, 0.0);
    for i in 0..c.len() {
        for j in i + 1..c.len() {
            if dist(c[i], c[j]) > far {
                (a, b, far) = (i, j, dist(c[i], c[j]));
            }
        }
    }
    if far < 1e-9 {
        return std::borrow::Cow::Borrowed(e);
    }
    let axis = unit(sub(c[b], c[a]));
    let mut sorted: Vec<usize> = (0..c.len()).collect();
    sorted.sort_by(|&i, &j| dot(sub(c[i], c[a]), axis).total_cmp(&dot(sub(c[j], c[a]), axis)));
    let given: Vec<usize> = (0..c.len()).collect();
    if path(&given) <= path(&sorted) * 1.01 + 1e-9 {
        return std::borrow::Cow::Borrowed(e);
    }
    let mut ev = e.clone();
    let sections: Vec<Selected> = sorted.iter().map(|&k| e.selection[idx[k]].clone()).collect();
    for (slot, s) in idx.iter().zip(sections) {
        ev.selection[*slot] = s;
    }
    std::borrow::Cow::Owned(ev)
}

fn loft(e: &Event) -> Reply {
    let ordered = loft_in_order(e);
    let e: &Event = &ordered;
    let kind = e.text("loft_style", "normal").to_owned();
    let closed_loft = e.flag("loft_closed", false);
    built_with_options(
        e,
        "Loft",
        "Select curves to loft",
        || {
            let cs = curves(e);
            // Sections in pick order, with points allowed (at the ends).
            let picked: Vec<&Selected> = e
                .selection
                .iter()
                .filter(|s| (s.kind == "curve" && s.points.len() >= 2) || (s.kind == "point" && !s.points.is_empty()))
                .collect();
            if picked.len() < 2 || cs.is_empty() {
                return Err("select two or more sections".into());
            }
            if let Some(g) = loft_exact(e, &picked, &kind, closed_loft) {
                // SplitAtTangents: a surface per smooth stretch of kinked sections.
                let g = g?;
                let parts = if e.flag("loft_split_at_tangents", false) { om9_addon_geom::surfedit::split_at_kinks(&g, 1) } else { vec![g] };
                let k = parts.len();
                let pieces = if k > 1 { format!(", {k} surfaces") } else { String::new() };
                return Ok((parts, format!("{} sections ({kind}){pieces}", cs.len())));
            }
            let closed = cs.iter().all(|c| c.closed);
            let n = 32;
            // A frame whose x is the first section's normal: the sections lie across it, so
            // their windings and starts can be matched (then back to world coordinates).
            let normal = shapes::loop_plane(&cs[0].points).map_or_else(
                || unit(sub(*cs[1].points.first().unwrap(), cs[0].points[0])),
                |p| p.1,
            );
            let side = if normal[0].abs() < 0.9 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            let f = Frame::new([0.0; 3], unit(cross(normal, side)), normal);
            let frames: Vec<(&Selected, Frame)> = cs.iter().map(|c| (*c, f)).collect();
            let rows_world: Vec<Vec<Vec3>> = local_profiles(&frames, n)
                .into_iter()
                .map(|r| r.into_iter().map(|q| f.point(q)).collect())
                .collect();
            let mut rows = closed_rows(rows_world, closed);
            if closed_loft {
                rows.push(rows[0].clone());
            }
            let deg = if kind == "straight" { 1 } else { 3 };
            let g = if kind == "loose" {
                surface_on_grid(&rows, [deg, 3])
            } else {
                surface_through(&rows, [deg, 3])
            }
            .ok_or("loft")?;
            Ok((vec![g], format!("{} sections ({kind})", cs.len())))
        },
    )
}

/// Coons patch through four boundary curves `[bottom (u), right (v), top (u), left (v)]`
/// given as point rows of matching corners.
pub fn coons(bottom: &[Vec3], top: &[Vec3], left: &[Vec3], right: &[Vec3]) -> Vec<Vec<Vec3>> {
    let (nu, nv) = (bottom.len(), left.len());
    let (p00, p10, p01, p11) = (bottom[0], bottom[nu - 1], top[0], top[nu - 1]);
    (0..nv)
        .map(|j| {
            let v = j as f64 / (nv - 1) as f64;
            (0..nu)
                .map(|i| {
                    let u = i as f64 / (nu - 1) as f64;
                    let lu = add(scale(bottom[i], 1.0 - v), scale(top[i], v));
                    let lv = add(scale(left[j], 1.0 - u), scale(right[j], u));
                    let b = add(
                        add(scale(p00, (1.0 - u) * (1.0 - v)), scale(p10, u * (1.0 - v))),
                        add(scale(p01, (1.0 - u) * v), scale(p11, u * v)),
                    );
                    sub(add(lu, lv), b)
                })
                .collect()
        })
        .collect()
}

/// Four boundary rows from 2–4 edge curves (2: ruled; 3: one side collapses) or one closed
/// boundary split in four.
fn boundary(cs: &[&Selected], n: usize) -> Result<[Vec<Vec3>; 4], String> {
    if cs.is_empty() {
        return Err("select the edge curves".into());
    }
    let rows: Vec<Vec<Vec3>> = if cs.len() == 1 && cs[0].closed {
        let p = resample(&dense(cs[0]), true, 4 * (n - 1));
        let mut q = p.clone();
        q.push(p[0]);
        (0..4)
            .map(|k| q[k * (n - 1)..=(k + 1) * (n - 1)].to_vec())
            .collect()
    } else {
        let mut pieces: Vec<Vec<Vec3>> = cs.iter().map(|c| resample(&dense(c), false, n)).collect();
        // Chain the curves end to end.
        let mut chain = vec![pieces.remove(0)];
        while !pieces.is_empty() {
            let tail = *chain.last().unwrap().last().unwrap();
            let (i, rev) = (0..pieces.len())
                .map(|i| {
                    (
                        i,
                        dist(pieces[i][0], tail),
                        dist(*pieces[i].last().unwrap(), tail),
                    )
                })
                .map(|(i, a, b)| if a <= b { (i, false, a) } else { (i, true, b) })
                .min_by(|a, b| a.2.total_cmp(&b.2))
                .map(|(i, r, _)| (i, r))
                .unwrap();
            let mut p = pieces.remove(i);
            if rev {
                p.reverse();
            }
            chain.push(p);
        }
        match chain.len() {
            2 => {
                // Ruled: the two curves (the second runs back) and straight sides.
                let (a, b) = (chain[0].clone(), chain[1].clone());
                let side = |p: Vec3, q: Vec3| {
                    (0..n)
                        .map(|k| add(p, scale(sub(q, p), k as f64 / (n - 1) as f64)))
                        .collect::<Vec<_>>()
                };
                vec![
                    a.clone(),
                    side(a[n - 1], b[0]),
                    b.clone(),
                    side(b[n - 1], a[0]),
                ]
            }
            3 => {
                let p = chain[2][n - 1];
                let mut c = chain.clone();
                c.push(vec![p; n]);
                c
            }
            4 => chain,
            _ => return Err("select 2, 3 or 4 edge curves (or one closed curve)".into()),
        }
    };
    let [a, b, c, d]: [Vec<Vec3>; 4] = rows.try_into().map_err(|_| "boundary".to_owned())?;
    Ok([a, b, c, d])
}

/// Rhino 5 EdgeSrf from 2, 3 or 4 exact curves: the surface's edges are the curves
/// themselves (2: the two curves are opposite edges, joined by straight lines; 3: the fourth
/// edge collapses to the corner). `None` when a curve has no exact form or they do not meet.
fn edge_srf_exact(cs: &[&Selected]) -> Option<Geo> {
    let all: Vec<Nc> = cs.iter().map(|s| exact_curve(s)).collect::<Option<_>>()?;
    let tol = 1e-3;
    let (bottom, right, top, left) = match all.len() {
        2 => {
            let (a, mut b) = (all[0].clone(), all[1].clone());
            if dist(a.start(), b.start()) + dist(a.end(), b.end()) > dist(a.start(), b.end()) + dist(a.end(), b.start()) {
                b = b.reversed();
            }
            let line = |p: Vec3, q: Vec3| Nc::from_geo(&Geo::Line { start: p, end: q });
            let (l, r) = (line(a.start(), b.start())?, line(a.end(), b.end())?);
            (a, r, b, l)
        }
        3 | 4 => {
            let c = exact::chain(&all, tol)?;
            if dist(c.last()?.end(), c[0].start()) > tol {
                return None;
            }
            let left = if c.len() == 4 { c[3].reversed() } else { exact::point_curve(c[0].start()) };
            (c[0].clone(), c[1].clone(), c[2].reversed(), left)
        }
        _ => return None,
    };
    let (rows, degree, knots) = exact::coons(&bottom, &right, &top, &left)?;
    Some(exact::surface(&rows, degree, knots))
}

fn patch(e: &Event) -> Reply {
    let label = if e.command == PATCH {
        "Patch"
    } else {
        "Edge Curves"
    };
    let select = if e.command == PATCH { "Select curves and points to patch" } else { "Select 2, 3, or 4 open curves" };
    let go = if e.command == PATCH { built_with_options } else { built_rhino_prompt };
    go(
        e,
        label,
        select,
        || {
            let cs = curves(e);
            if e.command == EDGE_CURVES {
                if let Some(g) = edge_srf_exact(&cs) {
                    return Ok((vec![g], format!("surface from {} edge curves", cs.len())));
                }
            } else {
                return patch_fit(e, &cs);
            }
            let n = 24;
            let [b0, r0, t0, l0] = boundary(&cs, n)?;
            // Chain order: bottom →, right ↑, top ←, left ↓. Coons wants top → and left ↑.
            let top: Vec<Vec3> = t0.into_iter().rev().collect();
            let left: Vec<Vec3> = l0.into_iter().rev().collect();
            let rows = coons(&b0, &top, &left, &r0);
            Ok((vec![surface(&rows)?], "surface from the boundary".into()))
        },
    )
}

/// Rhino 5 Patch: fit through the selected curves and points (Sample point spacing, U/V
/// spans, Stiffness), trimmed to the closed outer curve (Automatic trim).
fn patch_fit(e: &Event, cs: &[&Selected]) -> Result<(Vec<Geo>, String), String> {
    use om9_addon_geom::patch;
    let ncs: Vec<Nc> = cs.iter().filter_map(|c| nc_of(c)).collect();
    let points: Vec<Vec3> = e.selection.iter().filter(|s| s.kind == "point" && !s.points.is_empty()).map(|s| s.points[0]).collect();
    if ncs.is_empty() && points.len() < 3 {
        return Err("select curves or points".into());
    }
    let o = patch::Options {
        spacing: e.number("patch_spacing", 1.0).max(1e-4),
        u_spans: e.number("patch_u_spans", 10.0).round().clamp(1.0, 40.0) as usize,
        v_spans: e.number("patch_v_spans", 10.0).round().clamp(1.0, 40.0) as usize,
        stiffness: e.number("patch_stiffness", 1.0).max(0.0),
    };
    let fit = patch::patch(&ncs, &points, &o)?;
    let sheet = exact::surface(&fit.rows, fit.degree, fit.knots.clone());
    let what = format!("{} curves, {} points, {} mm from the input", ncs.len(), points.len(), fmt(fit.deviation));
    if !e.flag("patch_auto_trim", true) {
        return Ok((vec![sheet], what));
    }
    // The outer curve: a closed input curve, or the curves whose ends meet others' ends.
    let tol = 1e-3;
    let touches = |c: &Nc, p: Vec3| ncs.iter().any(|d| !std::ptr::eq(c, d) && (dist(d.start(), p) <= tol || dist(d.end(), p) <= tol));
    let boundary: Vec<Nc> = ncs.iter().filter(|c| touches(c, c.start()) && touches(c, c.end())).cloned().collect();
    let outer = ncs
        .iter()
        .filter(|c| c.closed(tol))
        .max_by(|a, b| {
            let span = |c: &Nc| {
                let (lo, hi) = (0..=32).map(|i| fit.flat(c.eval(i as f64 / 32.0))).fold(([f64::MAX; 2], [f64::MIN; 2]), |(lo, hi), p| {
                    ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])])
                });
                (hi[0] - lo[0]) * (hi[1] - lo[1])
            };
            span(a).total_cmp(&span(b))
        })
        .map(|c| vec![c.clone()])
        .or_else(|| (boundary.len() >= 2).then(|| patch::outer_loop(&boundary, tol)).flatten());
    let Some(outer) = outer else {
        return Ok((vec![sheet], what));
    };
    let on: Vec<Nc> = outer.iter().filter_map(|c| patch::on_patch(&fit, c)).collect();
    if on.len() != outer.len() {
        return Ok((vec![sheet], what));
    }
    // Display (where no B-Rep kernel runs): the patch's triangles inside the outer loop.
    let poly: Vec<[f64; 2]> = outer.iter().flat_map(|c| (0..32).map(move |i| c.eval(i as f64 / 32.0))).map(|p| fit.flat(p)).collect();
    let inside = |p: [f64; 2]| {
        let mut c = false;
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) {
                c = !c;
            }
        }
        c
    };
    let k = 48;
    let (lo, hi) = fit.range();
    let mut vertices = Vec::new();
    for i in 0..=k {
        for j in 0..=k {
            vertices.push(fit.at(i as f64 / k as f64, j as f64 / k as f64));
        }
    }
    let at = |i: usize, j: usize| (i * (k + 1) + j) as u32;
    let mut triangles = Vec::new();
    for i in 0..k {
        for j in 0..k {
            let mid = [
                lo[0] + (i as f64 + 0.5) / k as f64 * (hi[0] - lo[0]),
                lo[1] + (j as f64 + 0.5) / k as f64 * (hi[1] - lo[1]),
            ];
            if inside(mid) {
                triangles.push([at(i, j), at(i + 1, j), at(i + 1, j + 1)]);
                triangles.push([at(i, j), at(i + 1, j + 1), at(i, j + 1)]);
            }
        }
    }
    let display = Mesh { vertices, triangles }.geo("Patch", None, None);
    Ok((
        vec![Geo::Trimmed {
            surface: Box::new(sheet),
            loops: vec![on.iter().map(Nc::to_geo).collect()],
            display: Some(Box::new(display)),
        }],
        format!("{what}, trimmed"),
    ))
}

/// NetworkSrf NoAutoSort state: the first direction's curves (ids, in the order picked).
#[derive(Serialize, Deserialize, Default, Clone)]
struct NetworkState {
    first: Option<Vec<String>>,
}

/// Rhino 5 NetworkSrf NoAutoSort: Select curves in first direction (in order, Enter), Select
/// curves in second direction (in order, Enter); the surface runs through them as picked.
fn network_in_order(e: &Event) -> Reply {
    let label = "Curve Network";
    let mut st: NetworkState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    if matches!(e.input, Input::Start) {
        st = NetworkState::default();
    }
    let save = |st: &NetworkState| serde_json::to_value(st).unwrap_or(Value::Null);
    let enter = matches!(e.input, Input::Enter);
    let picked: Vec<&Selected> = curves(e);
    match &st.first {
        None => {
            if enter && picked.len() >= 2 {
                st.first = Some(picked.iter().map(|c| c.id.clone()).collect());
                return Reply::ask("Select curves in second direction. Press Enter when done", save(&st)).want(Want::Objects);
            }
            let r = Reply::ask("Select curves in first direction. Press Enter when done", save(&st)).want(Want::Objects);
            if enter { r.refuse(format!("{label}: select two or more curves")) } else { r }
        }
        Some(first) => {
            let second: Vec<&Selected> = picked.iter().filter(|c| !first.contains(&c.id)).copied().collect();
            if !enter || second.len() < 2 {
                let r = Reply::ask("Select curves in second direction. Press Enter when done", save(&st)).want(Want::Objects);
                return if enter { r.refuse(format!("{label}: select two or more curves")) } else { r };
            }
            let a: Option<Vec<Nc>> = first.iter().map(|id| e.selection.iter().find(|s| &s.id == id).and_then(nc_of)).collect();
            let b: Option<Vec<Nc>> = second.iter().map(|c| nc_of(c)).collect();
            let (Some(a), Some(b)) = (a, b) else {
                return Reply::ask("Select curves in second direction. Press Enter when done", save(&st)).want(Want::Objects).refuse(format!("{label}: a curve has no curve data"));
            };
            let tol = e.number("nw_edge_tolerance", 0.001).min(e.number("nw_interior_tolerance", 0.001)).max(1e-6);
            let gap = e.number("nw_cross_tolerance", 0.1).max(tol);
            match om9_addon_geom::network::network_in_order(&a, &b, tol, gap) {
                Ok(n) => Reply::finish(vec![exact::surface(&n.rows, n.degree, n.knots)])
                    .say(format!("{label}: {} × {} curves in the order picked, within {} mm", n.counts[0], n.counts[1], fmt(tol))),
                Err(why) => Reply::ask("Select curves in first direction. Press Enter when done", save(&NetworkState::default())).want(Want::Objects).refuse(format!("{label}: {why}")),
            }
        }
    }
}

fn network(e: &Event) -> Reply {
    if e.flag("nw_no_auto_sort", false) {
        return network_in_order(e);
    }
    built_with_options(
        e,
        "Curve Network",
        "Select curves in network",
        || {
            let cs = curves(e);
            if cs.len() < 3 {
                return Err("select at least three curves".into());
            }
            // An exact-curve Gordon surface through every curve (Rhino 5 NetworkSrf; closed
            // curves make one direction close round); the edge / interior tolerance is how
            // closely it follows them.
            {
                let ncs: Vec<Nc> = cs.iter().filter_map(|c| nc_of(c)).collect();
                if ncs.len() == cs.len() {
                    let tol = e.number("nw_edge_tolerance", 0.001).min(e.number("nw_interior_tolerance", 0.001)).max(1e-6);
                    let gap = e.number("nw_cross_tolerance", 0.1).max(tol);
                    let n = om9_addon_geom::network::network(&ncs, tol, gap)?;
                    return Ok((
                        vec![exact::surface(&n.rows, n.degree, n.knots)],
                        format!("{} × {} curves, within {} mm", n.counts[0], n.counts[1], fmt(tol)),
                    ));
                }
            }
            // Split into two families by direction (end to end vectors).
            let dir = |c: &Selected| unit(sub(*c.points.last().unwrap(), c.points[0]));
            let d0 = dir(cs[0]);
            let (a, b): (Vec<&Selected>, Vec<&Selected>) =
                cs.iter().partition(|c| dot(dir(c), d0).abs() > 0.5);
            let (sections, guides) = if a.len() >= 2 { (a, b) } else { (b, a) };
            if sections.len() < 2 {
                return Err("the network needs two or more curves running the same way".into());
            }
            // Order the sections along the guide (or along the perpendicular).
            let along = guides
                .first()
                .map_or_else(|| unit(cross(d0, [0.0, 0.0, 1.0])), |g| dir(g));
            let mut s = sections.clone();
            s.sort_by(|p, q| dot(p.points[0], along).total_cmp(&dot(q.points[0], along)));
            let n = 32;
            let rows: Vec<Vec<Vec3>> = s
                .iter()
                .map(|c| {
                    let mut r = resample(&dense(c), false, n);
                    if dot(sub(r[n - 1], r[0]), d0) < 0.0 {
                        r.reverse();
                    }
                    r
                })
                .collect();
            Ok((
                vec![surface(&rows)?],
                format!("{} × {} curves", s.len(), guides.len()),
            ))
        },
    )
}

fn planar(e: &Event) -> Reply {
    built_rhino_prompt(
        e,
        "Planar Curves",
        "Select planar curves to build surface",
        || {
            let cs: Vec<&Selected> = curves(e).into_iter().filter(|c| c.closed).collect();
            if cs.is_empty() {
                return Err("select closed planar curves".into());
            }
            let (o, n) = shapes::loop_plane(&cs[0].points).ok_or("the curve is not planar")?;
            let f = Frame::new(o, n, sub(cs[0].points[0], o));
            let flat = |c: &Selected| -> Vec<[f64; 2]> {
                dense(c)
                    .iter()
                    .map(|&p| {
                        let l = f.local(p);
                        [l[0], l[1]]
                    })
                    .collect()
            };
            let outlines: Vec<Vec<[f64; 2]>> = cs.iter().map(|c| flat(c)).collect();
            let inside = |p: [f64; 2], poly: &[[f64; 2]]| {
                let mut c = false;
                for i in 0..poly.len() {
                    let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                    if (a[1] > p[1]) != (b[1] > p[1])
                        && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1])
                    {
                        c = !c;
                    }
                }
                c
            };
            // Rhino: a curve wholly within another is a hole; curves that only overlap make
            // separate surfaces. "Wholly within": every sample inside.
            let within = |h: &[[f64; 2]], poly: &[[f64; 2]]| {
                let step = (h.len() / 64).max(1);
                h.iter().step_by(step).all(|p| inside(*p, poly))
            };
            let mut out = Vec::new();
            for (i, o_) in outlines.iter().enumerate() {
                let depth = outlines
                    .iter()
                    .enumerate()
                    .filter(|(j, other)| *j != i && within(o_, other))
                    .count();
                if depth % 2 == 1 {
                    continue;
                }
                // Holes: the curves right inside this one (one level deeper).
                let hole_ids: Vec<usize> = outlines
                    .iter()
                    .enumerate()
                    .filter(|(j, h)| {
                        *j != i && within(h, o_) && {
                            outlines
                                .iter()
                                .enumerate()
                                .filter(|(k, other)| *k != *j && within(h, other))
                                .count()
                                == depth + 1
                        }
                    })
                    .map(|(j, _)| j)
                    .collect();
                let holes: Vec<Vec<[f64; 2]>> = hole_ids.iter().map(|j| outlines[*j].clone()).collect();
                let poly = shapes::bridge_holes(o_, &holes);
                let tris = shapes::triangulate(&poly);
                let m = Mesh {
                    vertices: poly.iter().map(|p| f.point([p[0], p[1], 0.0])).collect(),
                    triangles: tris
                        .iter()
                        .map(|t| [t[0] as u32, t[1] as u32, t[2] as u32])
                        .collect(),
                };
                let display = m.geo("Planar surface", None, None);
                // Rhino's PlanarSrf: a plane trimmed by the curves themselves (exact NURBS
                // loops), the holes inside. The mesh shows where no B-Rep kernel runs.
                let ring = |j: usize| -> Geo {
                    exact_curve(cs[j]).map_or_else(
                        || {
                            let pts = dense(cs[j]);
                            let mut q = pts.clone();
                            if dist(q[0], *q.last().unwrap()) > 1e-9 {
                                q.push(q[0]);
                            }
                            Nc::from_geo(&Geo::Polyline { points: q, closed: false })
                                .map(|c| c.to_geo())
                                .unwrap_or(Geo::Polyline { points: pts, closed: true })
                        },
                        |c| c.to_geo(),
                    )
                };
                let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
                for p in o_ {
                    for a in 0..2 {
                        lo[a] = lo[a].min(p[a]);
                        hi[a] = hi[a].max(p[a]);
                    }
                }
                let pad = ((hi[0] - lo[0]).max(hi[1] - lo[1]) * 0.01).max(1e-3);
                let corner = |x: f64, y: f64| f.point([x, y, 0.0]);
                let sheet = Geo::Surface {
                    degree: [1, 1],
                    size: [2, 2],
                    points: vec![
                        corner(lo[0] - pad, lo[1] - pad),
                        corner(lo[0] - pad, hi[1] + pad),
                        corner(hi[0] + pad, lo[1] - pad),
                        corner(hi[0] + pad, hi[1] + pad),
                    ],
                    weights: vec![1.0; 4],
                    knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
                };
                let mut loops = vec![vec![ring(i)]];
                loops.extend(hole_ids.into_iter().map(|j| vec![ring(j)]));
                out.push(Geo::Trimmed {
                    surface: Box::new(sheet),
                    loops,
                    display: Some(Box::new(display)),
                });
            }
            let k = out.len();
            Ok((out, format!("{k} planar surfaces")))
        },
    )
}

/// Rhino 5 Plane: the rectangle is drawn as the Rectangle command draws it (`First corner of
/// plane ( Deformable 3Point Vertical Center )`, other corner or a typed length then width),
/// and becomes a planar surface. Deformable: degree and control point counts in u and v
/// (UDegree, VDegree, UPointCount, VPointCount; the surface stays the same plane).
#[derive(Serialize, Deserialize)]
struct PlaneState {
    rect: Value,
    deformable: bool,
    degree: [usize; 2],
    count: [usize; 2],
}

impl Default for PlaneState {
    fn default() -> Self {
        PlaneState { rect: Value::Null, deformable: false, degree: [3, 3], count: [4, 4] }
    }
}

fn plane_surface(corners: &[Vec3], st: &PlaneState) -> Option<Geo> {
    let [a, b, c, d] = [corners.first()?, corners.get(1)?, corners.get(2)?, corners.get(3)?];
    let (degree, count) = if st.deformable {
        let pu = st.degree[0].clamp(1, 11);
        let pv = st.degree[1].clamp(1, 11);
        ([pu, pv], [st.count[0].max(pu + 1), st.count[1].max(pv + 1)])
    } else {
        ([1, 1], [2, 2])
    };
    // Poles at the Greville points of uniform clamped knots: a bilinear sheet is exact.
    let knots = |n: usize, p: usize| {
        let k = om9_addon_geom::clamped_uniform(n, p);
        let last = *k.last().unwrap();
        k.iter().map(|x| x / last).collect::<Vec<f64>>()
    };
    let (ku, kv) = (knots(count[0], degree[0]), knots(count[1], degree[1]));
    let greville = |k: &[f64], n: usize, p: usize| -> Vec<f64> {
        (0..n).map(|i| k[i + 1..=i + p].iter().sum::<f64>() / p as f64).collect()
    };
    let (gu, gv) = (greville(&ku, count[0], degree[0]), greville(&kv, count[1], degree[1]));
    let lerp = |p: Vec3, q: Vec3, t: f64| add(p, scale(sub(q, p), t));
    let mut points = Vec::with_capacity(count[0] * count[1]);
    for u in &gu {
        for v in &gv {
            points.push(lerp(lerp(*a, *b, *u), lerp(*d, *c, *u), *v));
        }
    }
    Some(Geo::Surface {
        degree,
        size: count,
        weights: vec![1.0; points.len()],
        points,
        knots: [ku, kv],
    })
}

fn plane(e: &Event) -> Reply {
    let mut st: PlaneState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    let ours = ["Deformable", "UDegree", "VDegree", "UPointCount", "VPointCount"];
    let tokens = |st: &PlaneState| {
        let mut t = vec![OptionToken::toggle("Deformable", st.deformable)];
        if st.deformable {
            t.push(OptionToken::number("UDegree", Some(st.degree[0] as f64)));
            t.push(OptionToken::number("VDegree", Some(st.degree[1] as f64)));
            t.push(OptionToken::number("UPointCount", Some(st.count[0] as f64)));
            t.push(OptionToken::number("VPointCount", Some(st.count[1] as f64)));
        }
        t
    };
    let mut refuse = None;
    let mut inner = e.clone();
    inner.state = st.rect.clone();
    if let Input::Option { name, value } = &e.input {
        if ours.contains(&name.as_str()) {
            let num = value.as_deref().and_then(om9_addon_abi::session::parse_number);
            match name.as_str() {
                "Deformable" => st.deformable = match value.as_deref() {
                    Some(v) => v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("true"),
                    None => !st.deformable,
                },
                _ => match num.filter(|v| v.fract() == 0.0 && *v >= 1.0 && *v <= 100.0) {
                    Some(v) => {
                        let v = v as usize;
                        match name.as_str() {
                            "UDegree" => st.degree[0] = v.min(11),
                            "VDegree" => st.degree[1] = v.min(11),
                            "UPointCount" => st.count[0] = v.max(2),
                            _ => st.count[1] = v.max(2),
                        }
                    }
                    None => refuse = Some(format!("{name}: a whole number from 1 to 100")),
                },
            }
            // Ask again from where the rectangle is (a hover replays its prompt).
            inner.input = Input::Start;
        } else if name == "Rounded" || name == "Corner" || name == "Rho" {
            refuse = Some(format!("Unknown option {name}"));
            inner.input = Input::Start;
        }
    }
    let mut r = om9_curves::rect::step(&inner);
    st.rect = r.state.clone();
    // Rectangles become planes, previews and results alike.
    let corners = |g: &Geo| match g {
        Geo::Polyline { points, .. } if points.len() == 4 => Some(points.clone()),
        _ => None,
    };
    r.preview = r.preview.iter().filter_map(|g| plane_surface(&corners(g)?, &st)).collect();
    r.create = r.create.iter().filter_map(|g| plane_surface(&corners(g)?, &st)).collect();
    if r.done && !r.create.is_empty() {
        for m in &mut r.messages {
            *m = m.replacen("Rectangle", "Plane", 1);
        }
    }
    r.prompt = r.prompt.replace("First corner of rectangle", "First corner of plane");
    r.options.retain(|o| o.name != "Rounded");
    let mut opts = tokens(&st);
    opts.extend(r.options.drain(..));
    r.options = opts;
    r.state = serde_json::to_value(&st).unwrap_or(Value::Null);
    if let Some(why) = refuse {
        r.error = Some(why);
    }
    r
}

// ---- revolve ---------------------------------------------------------------------------------

/// The NURBS of a curve: exact when it is one, else fitted through its samples.
fn curve_nurbs(s: &Selected) -> Option<(usize, Vec<Vec3>, Vec<f64>, Vec<f64>)> {
    // Exact for every curve kind the host describes (lines, polylines, circles, arcs, NURBS).
    if let Some(c) = exact_curve(s) {
        return Some((
            c.degree,
            c.points.iter().map(|p| exact::euclid(*p)).collect(),
            c.points.iter().map(|p| p[3]).collect(),
            c.knots,
        ));
    }
    match &s.exact {
        Some(Geo::Nurbs {
            degree,
            points,
            weights,
            knots,
        }) => {
            let w = if weights.is_empty() {
                vec![1.0; points.len()]
            } else {
                weights.clone()
            };
            Some((*degree, points.clone(), w, knots.clone()))
        }
        Some(Geo::Line { start, end }) => Some((
            1,
            vec![*start, *end],
            vec![1.0; 2],
            vec![0.0, 0.0, 1.0, 1.0],
        )),
        _ => match interpolate(&dense(s), 3, s.closed)? {
            Geo::Nurbs {
                degree,
                points,
                knots,
                ..
            } => Some((degree, points.clone(), vec![1.0; points.len()], knots)),
            Geo::Polyline { points, .. } => {
                let n = points.len();
                let k = om9_addon_geom::clamped_uniform(n, 1);
                let last = *k.last().unwrap();
                Some((
                    1,
                    points,
                    vec![1.0; n],
                    k.iter().map(|v| v / last).collect(),
                ))
            }
            _ => None,
        },
    }
}

/// An exact surface of revolution: the profile's NURBS swept by rational quadratic arcs.
pub fn revolve_surface(
    profile: (usize, Vec<Vec3>, Vec<f64>, Vec<f64>),
    axis_o: Vec3,
    axis_d: Vec3,
    start: f64,
    angle: f64,
) -> Geo {
    let (pv, poles, wv, kv) = profile;
    let arcs = (angle.abs() / FRAC_PI_2 - 1e-9).ceil().max(1.0) as usize;
    let d = angle / arcs as f64;
    let wm = (d / 2.0).cos();
    let nu = 2 * arcs + 1;
    let mut ku = vec![0.0; 3];
    for k in 1..arcs {
        let t = k as f64 / arcs as f64;
        ku.push(t);
        ku.push(t);
    }
    ku.extend([1.0; 3]);
    let a = unit(axis_d);
    let rot = |p: Vec3, th: f64, stretch: f64| -> Vec3 {
        let c = add(axis_o, scale(a, dot(sub(p, axis_o), a)));
        let r = sub(p, c);
        let y = cross(a, r);
        add(
            c,
            scale(add(scale(r, th.cos()), scale(y, th.sin())), stretch),
        )
    };
    let nv = poles.len();
    let mut points = Vec::with_capacity(nu * nv);
    let mut weights = Vec::with_capacity(nu * nv);
    for i in 0..nu {
        let th = start + d * i as f64 / 2.0;
        let mid = i % 2 == 1;
        for (j, p) in poles.iter().enumerate() {
            points.push(rot(*p, th, if mid { 1.0 / wm } else { 1.0 }));
            weights.push(wv[j] * if mid { wm } else { 1.0 });
        }
    }
    Geo::Surface {
        degree: [2, pv],
        size: [nu, nv],
        points,
        weights,
        knots: [ku, kv],
    }
}

/// Rhino 5 Revolve: curves, start of the axis, end of the axis, then the revolution angle
/// (default 360; the pointer sets it, FullCircle makes 360). Options as on the Rhino 5
/// command line: StartAngle, FullCircle, Deformable with PointCount (a non-rational degree 3
/// surface), DeleteInput. Exact (rational) otherwise.
fn revolve(e: &Event) -> Reply {
    let flow = Flow::new("Revolve")
        .select_prompt("Select curves to revolve")
        .point("Start of revolve axis")
        .point("End of revolve axis")
        .value("Revolution angle", e.number("rev_angle", 360.0))
        .num("StartAngle", e.number("rev_start", 0.0))
        .toggle("FullCircle", false)
        .toggle("Deformable", false)
        .num("PointCount", 8.0)
        .toggle("SplitAtTangents", e.flag("rev_split_at_tangents", false))
        .toggle("DeleteInput", false);
    let profiles: Vec<(String, (usize, Vec<Vec3>, Vec<f64>, Vec<f64>))> = curves(e)
        .iter()
        .filter_map(|s| Some((s.id.clone(), curve_nurbs(s)?)))
        .collect();
    // The angle the pointer shows around the axis, from the profile's own side.
    let pointer_angle = |a: Vec3, b: Vec3, at: Vec3| -> Option<f64> {
        let ax = unit(sub(b, a));
        let radial = |p: Vec3| {
            let r = sub(p, a);
            sub(r, scale(ax, dot(r, ax)))
        };
        let (_, (_, poles, _, _)) = profiles.first()?;
        let far = poles.iter().copied().max_by(|p, q| norm(radial(*p)).total_cmp(&norm(radial(*q))))?;
        let (r0, r1) = (radial(far), radial(at));
        if norm(r0) < 1e-12 || norm(r1) < 1e-12 {
            return None;
        }
        let (x, y) = (unit(r0), unit(cross(ax, r0)));
        let t = dot(r1, y).atan2(dot(r1, x)).to_degrees();
        Some(if t <= 1e-9 { t + 360.0 } else { t })
    };
    let make = |c: &Collected, angle_deg: f64| -> Result<Vec<Geo>, String> {
        let (Some(a), Some(b)) = (c.p(0), c.p(1)) else {
            return Err("pick the axis".into());
        };
        if dist(a, b) < 1e-9 {
            return Err("the axis needs two different points".into());
        }
        if profiles.is_empty() {
            return Err("select the profile curves".into());
        }
        let angle = if c.yes(&flow, "FullCircle") { 360.0 } else { angle_deg };
        if !(angle.abs() > 1e-9 && angle.abs() <= 360.0 + 1e-9) {
            return Err("the revolution angle must be more than 0 and at most 360".into());
        }
        let start = c.num(&flow, "StartAngle").to_radians();
        let mut out: Vec<Geo> = profiles
            .iter()
            .map(|(_, p)| revolve_surface(p.clone(), a, sub(b, a), start, angle.to_radians()))
            .collect();
        // SplitAtTangents: a surface per smooth stretch of a kinked profile (v runs along it).
        if c.yes(&flow, "SplitAtTangents") && !c.yes(&flow, "Deformable") {
            out = out.iter().flat_map(|g| om9_addon_geom::surfedit::split_at_kinks(g, 1)).collect();
        }
        if c.yes(&flow, "Deformable") {
            let count = (c.num(&flow, "PointCount").round() as usize).max(4);
            out = out
                .iter()
                .filter_map(|g| {
                    let s = Srf::of(g)?;
                    // Like the exact surface: u around (`count` points), v along the profile;
                    // degree 3 both ways, not rational.
                    let nv = 4.max(match g { Geo::Surface { size, .. } => size[1] * 2, _ => 4 });
                    let rows: Vec<Vec<Vec3>> = (0..count)
                        .map(|i| (0..nv).map(|j| s.at_st(i as f64 / (count - 1) as f64, j as f64 / (nv - 1) as f64)).collect())
                        .collect();
                    surface_through(&rows, [3, 3])
                })
                .collect();
        }
        Ok(out)
    };
    let step = |e: &Event| flow.step(
        e,
        &|c, h| {
            // At the angle step the pointer sets the angle; before, a full turn previews.
            let angle = match (c.p(1), h) {
                (Some(b), Some(at)) => c.p(0).and_then(|a| pointer_angle(a, b, at)).unwrap_or(360.0),
                _ => 360.0,
            };
            let mut c2 = c.clone();
            if c2.p(1).is_none() {
                if let Some(at) = h {
                    c2.answers.push(om9_addon_geom::cmd::Answer::Point(at));
                }
            }
            Show {
                geo: make(&c2, angle).unwrap_or_default(),
                ..Default::default()
            }
        },
        &|c| {
            // Typed (or Enter: the default), or clicked: the angle the click shows.
            let angle = match (c.p(2), c.p(0), c.p(1)) {
                (Some(at), Some(a), Some(b)) => pointer_angle(a, b, at).ok_or("pick away from the axis")?,
                _ => c.n(0).unwrap_or(flow_default(&flow, "Revolution angle", 360.0)),
            };
            let out = make(c, angle)?;
            let n = out.len();
            let shown = if c.yes(&flow, "FullCircle") { 360.0 } else { angle };
            let mut r = Reply::finish(out).say(format!("Revolve: {n} surfaces, {}°", fmt(shown)));
            if c.yes(&flow, "DeleteInput") {
                r.delete = profiles.iter().map(|(id, _)| id.clone()).collect();
            }
            Ok(r)
        },
    );
    let r = step(e);
    // FullCircle leaves no angle to ask for.
    let full = r.options.iter().any(|o| o.name == "FullCircle" && o.value.as_deref() == Some("Yes"));
    if !r.done && r.error.is_none() && full && r.prompt.starts_with("Revolution angle") {
        return step(&Event { state: r.state, input: Input::Enter, ..e.clone() });
    }
    r
}

/// The default of a number step (as the flow was built with it).
fn flow_default(flow: &Flow, prompt: &str, fallback: f64) -> f64 {
    flow.needs
        .iter()
        .find_map(|n| match n {
            om9_addon_geom::cmd::Need::Number(p, d) | om9_addon_geom::cmd::Need::Value(p, d)
                if p == prompt =>
            {
                Some(*d)
            }
            _ => None,
        })
        .unwrap_or(fallback)
}

fn curve_nc(c: &om9_addon_geom::pick::CurveRef) -> Option<Nc> {
    if let Some(g) = &c.exact
        && let Some(n) = Nc::from_geo(g)
    {
        return Some(n);
    }
    Nc::from_geo(&interpolate(&c.pts, 3, c.closed)?)
}

/// Rhino 5 RailRevolve: profile, rail, axis start, axis end; ScaleHeight. Exact.
fn rail_revolve(e: &Event) -> Reply {
    let flow = Flow::new("Rail Revolve")
        .curve("Select profile curve")
        .curve("Select rail curve")
        .point("Start of RailRevolve axis")
        .point("End of RailRevolve axis")
        .toggle("ScaleHeight", e.flag("rr_scale_height", false));
    let make = |c: &Collected, end: Option<Vec3>| -> Result<Geo, String> {
        let (Some((prof, _)), Some((rail, _))) = (c.curve(0), c.curve(1)) else {
            return Err("select the profile, then the rail".into());
        };
        let (Some(o), Some(b)) = (c.p(0), c.p(1).or(end)) else {
            return Err("pick the axis".into());
        };
        let prof = curve_nc(prof).ok_or("the profile has no curve")?;
        let rail = curve_nc(rail).ok_or("the rail has no curve")?;
        Ok(sweep::rail_revolve(&prof, &rail, o, b, c.yes(&flow, "ScaleHeight"))?.geo())
    };
    flow.step(
        e,
        &|c, h| Show {
            geo: make(c, h).into_iter().collect(),
            ..Default::default()
        },
        &|c| Ok(Reply::finish(vec![make(c, None)?]).say("Rail Revolve: exact")),
    )
}

/// Rhino 5 ExtrudeCrv (Matrix "Extrude All"): curves, then `Extrusion distance <d>` along
/// the curve's own normal (the CPlane's when it is not planar): typed, Enter for the default, or a click (its height over the first
/// curve's start; the preview follows the pointer). BothSides, Solid, DeleteInput. Exact:
/// each surface is the curve's own NURBS and its copy moved (degree 1 across). Solid=Yes caps
/// closed planar curves (the curves inside one in its plane are its holes) into exact solids.
fn extrude_all(e: &Event) -> Reply {
    extrude_crv(e, "Extrude All", false)
}

/// Rhino 5 ExtrudeCrv: "Select curves to extrude", Enter, then "Extrusion distance"
/// (typed or picked, preview follows the mouse) with BothSides / Solid / DeleteInput on the
/// command line. `solid` is Solid's default (Yes for Matrix's Solid menu Extrude).
pub fn extrude_crv(e: &Event, title: &str, solid: bool) -> Reply {
    let flow = Flow::new(title)
        .select_prompt("Select curves to extrude")
        .value("Extrusion distance", e.number("ea_distance", 2.0))
        .toggle("BothSides", e.flag("ea_both_sides", false))
        .toggle("Solid", e.flag("ea_solid", solid))
        .toggle("DeleteInput", false);
    let picked = curves(e);
    let cplane = e.plane.normal();
    // Rhino: a planar curve goes square to its own plane, whichever view is active; any other
    // along the CPlane normal.
    let way = |c: &Selected| flat_normal(&c.points, cplane).unwrap_or(cplane);
    let n = picked.first().map_or(cplane, |c| way(c));
    let base = picked.first().and_then(|c| c.points.first().copied());
    let height = |at: Vec3| base.map(|b| dot(sub(at, b), n));
    let make = |d: f64, both: bool, solid: bool| -> Result<Vec<Geo>, String> {
        if picked.is_empty() {
            return Err("select curves to extrude".into());
        }
        if !(d.abs() > 1e-9 && d.is_finite()) {
            return Err("the extrusion distance must not be 0".into());
        }
        let ncs: Vec<(Vec3, Nc)> = picked
            .iter()
            .filter_map(|s| Some((way(s), exact_curve(s).or_else(|| {
                    // No exact form: the displayed polyline itself (degree 1, corners kept),
                    // as Rhino extrudes a polyline into flat faces.
                    let mut q = s.points.clone();
                    if s.closed && dist(q[0], *q.last()?) > 1e-9 {
                        q.push(q[0]);
                    }
                    (q.len() >= 2).then(|| Nc {
                        degree: 1,
                        knots: om9_addon_geom::clamped_uniform(q.len(), 1),
                        points: q.iter().map(|p| [p[0], p[1], p[2], 1.0]).collect(),
                    })
                })?)))
            .collect();
        // Curves that go the same way are extruded together: one inside another is its hole.
        let mut ways: Vec<(Vec3, Vec<Nc>)> = Vec::new();
        for (n, c) in ncs {
            match ways.iter_mut().find(|(m, _)| dist(*m, n) < 1e-6) {
                Some((_, list)) => list.push(c),
                None => ways.push((n, vec![c])),
            }
        }
        Ok(ways.iter().flat_map(|(n, list)| {
            extruded(list, if both { scale(*n, -d) } else { [0.0; 3] }, scale(*n, d), solid)
        }).collect())
    };
    flow.step(
        e,
        &|c, h| {
            let d = match h.and_then(height) {
                Some(d) if c.answers.is_empty() && d.abs() > 1e-9 => d,
                _ => flow_default(&flow, "Extrusion distance", 2.0),
            };
            Show {
                geo: make(d, c.yes(&flow, "BothSides"), c.yes(&flow, "Solid")).unwrap_or_default(),
                ..Default::default()
            }
        },
        &|c| {
            let d = match c.p(0) {
                Some(at) => height(at).ok_or("select curves to extrude")?,
                None => c.n(0).unwrap_or(flow_default(&flow, "Extrusion distance", 2.0)),
            };
            let out = make(d, c.yes(&flow, "BothSides"), c.yes(&flow, "Solid"))?;
            let solids = out.iter().filter(|g| matches!(g, Geo::Brep { .. })).count();
            let what = if solids > 0 {
                format!("{solids} solids, {} surfaces", out.len() - solids)
            } else {
                format!("{} surfaces", out.len())
            };
            let mut r = Reply::finish(out).say(format!("{title}: {what}, {} mm", fmt(d)));
            if c.yes(&flow, "DeleteInput") {
                r.delete = picked.iter().map(|s| s.id.clone()).collect();
            }
            Ok(r)
        },
    )
}

/// The normal of the plane a curve lies in: on the side of `up`, or, for a plane that holds
/// `up`, towards the viewer of the right, front or top view. `None` for a straight or
/// non-planar curve.
fn flat_normal(points: &[Vec3], up: Vec3) -> Option<Vec3> {
    let a = *points.first()?;
    let size = points.iter().map(|p| dist(*p, a)).fold(0.0, f64::max);
    if size < 1e-9 { return None; }
    let far = *points.iter().max_by(|p, q| dist(**p, a).total_cmp(&dist(**q, a)))?;
    let u = unit(sub(far, a));
    let off = |p: &Vec3| { let d = sub(*p, a); sub(d, scale(u, dot(d, u))) };
    let side = points.iter().map(off).max_by(|p, q| norm(*p).total_cmp(&norm(*q)))?;
    if norm(side) < 1e-6 * size { return None; }
    let n = unit(cross(u, side));
    if points.iter().any(|p| dot(sub(*p, a), n).abs() > 1e-6 * size.max(1.0)) { return None; }
    let toward = dot(n, up);
    let toward = if toward.abs() > 1e-6 { toward } else {
        let k = (0..3).max_by(|&i, &j| (n[i].abs() + 1e-9 * i as f64).total_cmp(&(n[j].abs() + 1e-9 * j as f64)))?;
        if k == 1 { -n[1] } else { n[k] }
    };
    Some(if toward < 0.0 { scale(n, -1.0) } else { n })
}

/// The surface swept by curve `c` from offset `lo` to `hi` (exact: the curve and its moved
/// copy, degree 1 across).
fn swept(c: &Nc, lo: Vec3, hi: Vec3) -> Geo {
    let shift = |v: Vec3| -> Vec<om9_addon_geom::exact::H> {
        c.points
            .iter()
            .map(|p| [p[0] + v[0] * p[3], p[1] + v[1] * p[3], p[2] + v[2] * p[3], p[3]])
            .collect()
    };
    exact::surface(&[shift(lo), shift(hi)], [1, c.degree], [vec![0.0, 0.0, 1.0, 1.0], c.knots.clone()])
}

/// As [`swept`], with the curve as the first direction (Rhino's order for an extruded curve).
fn along_then_up(c: &Nc, lo: Vec3, hi: Vec3) -> Geo {
    let rows: Vec<Vec<om9_addon_geom::exact::H>> = c.points.iter()
        .map(|p| [lo, hi].iter().map(|v| [p[0] + v[0] * p[3], p[1] + v[1] * p[3], p[2] + v[2] * p[3], p[3]]).collect()).collect();
    exact::surface(&rows, [c.degree, 1], [c.knots.clone(), vec![0.0, 0.0, 1.0, 1.0]])
}

/// Curve `c` moved by `v`.
fn moved(c: &Nc, v: Vec3) -> Nc {
    Nc { points: c.points.iter().map(|p| [p[0] + v[0] * p[3], p[1] + v[1] * p[3], p[2] + v[2] * p[3], p[3]]).collect(), ..c.clone() }
}

/// Points along curve `c` over its whole domain (closing point left out).
/// Points along a closed curve for a display mesh: every knot (a letter's corners stay sharp)
/// and at least `per` points inside each span (96 in all at least; 1 per span for a
/// polyline), at most about 2000 in all.
fn along_spans(c: &Nc, per: usize) -> Vec<Vec3> {
    let (a, b) = (c.knots[c.degree], c.knots[c.knots.len() - c.degree - 1]);
    let mut ks: Vec<f64> = c.knots.iter().copied().filter(|k| *k >= a && *k <= b).collect();
    ks.dedup_by(|x, y| (*x - *y).abs() < 1e-12);
    if ks.len() < 2 {
        return along(c, 96);
    }
    let spans = ks.len() - 1;
    let per = if c.degree == 1 { 1 } else { per.max(96usize.div_ceil(spans)).min((2000 / spans).max(1)) };
    let mut out = Vec::with_capacity(spans * per);
    for w in ks.windows(2) {
        for j in 0..per {
            out.push(c.eval(w[0] + (w[1] - w[0]) * j as f64 / per as f64));
        }
    }
    out
}

fn along(c: &Nc, n: usize) -> Vec<Vec3> {
    let (a, b) = (c.knots[c.degree], c.knots[c.knots.len() - c.degree - 1]);
    (0..n).map(|i| c.eval(a + (b - a) * i as f64 / n as f64)).collect()
}

/// The plane of a closed planar curve (a point on it, its unit normal), or `None` when the
/// curve is open, flat to a line or not planar.
fn curve_plane(c: &Nc) -> Option<(Vec3, Vec3)> {
    let pts = along(c, 64);
    let size = pts.iter().map(|p| dist(*p, pts[0])).fold(0.0, f64::max);
    if !c.closed(1e-6 * size.max(1.0)) || size < 1e-9 {
        return None;
    }
    let mut nrm = [0.0; 3];
    for i in 0..pts.len() {
        nrm = add(nrm, cross(pts[i], pts[(i + 1) % pts.len()]));
    }
    if norm(nrm) < 1e-12 * size * size {
        return None;
    }
    let nrm = unit(nrm);
    let tol = 1e-6 * size.max(1.0);
    pts.iter().all(|p| dot(sub(*p, pts[0]), nrm).abs() <= tol).then_some((pts[0], nrm))
}

/// Even-odd point in polygon.
fn in_polygon(p: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let mut inside = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            inside = !inside;
        }
    }
    inside
}

/// Closed planar curves nested in their planes: for each outline (even depth), the curves
/// directly inside it (its holes). `planes[i]` is `None` for a curve that is open or not
/// planar; such curves are in no group.
fn nested(curves: &[Nc]) -> (Vec<Option<(Vec3, Vec3)>>, Vec<(usize, Vec<usize>)>) {
    let planes: Vec<Option<(Vec3, Vec3)>> = curves.iter().map(curve_plane).collect();
    // In the same plane, and inside: its first point inside the other's outline.
    let inside = |i: usize, j: usize| -> bool {
        let (Some((pi, ni)), Some((pj, nj))) = (planes[i], planes[j]) else { return false };
        let size = along(&curves[j], 16).iter().map(|p| dist(*p, pj)).fold(0.0, f64::max).max(1.0);
        if i == j || norm(cross(ni, nj)) > 1e-6 || dot(sub(pi, pj), nj).abs() > 1e-6 * size {
            return false;
        }
        let f = Frame::new(pj, nj, [1.0, 0.0, 0.0]);
        let poly: Vec<[f64; 2]> = along(&curves[j], 128).iter().map(|p| { let l = f.local(*p); [l[0], l[1]] }).collect();
        let q = f.local(pi);
        in_polygon([q[0], q[1]], &poly)
    };
    let depth: Vec<usize> = (0..curves.len()).map(|i| (0..curves.len()).filter(|&j| inside(i, j)).count()).collect();
    let groups = (0..curves.len())
        .filter(|&i| planes[i].is_some() && depth[i] % 2 == 0)
        .map(|i| (i, (0..curves.len()).filter(|&j| depth[j] == depth[i] + 1 && inside(j, i)).collect()))
        .collect();
    (planes, groups)
}

/// The trimmed plane of outline `c` with `holes`, moved by `v`.
fn planar_face(c: &Nc, holes: &[&Nc], origin: Vec3, nrm: Vec3, v: Vec3) -> Geo {
    let holes: Vec<Vec<Nc>> = holes.iter().map(|h| vec![(*h).clone()]).collect();
    planar_cap(c, std::slice::from_ref(c), &holes, origin, nrm, v)
}

/// The trimmed plane of outline `c` drawn as the curves `outer` end to end, each hole as its
/// own curves, moved by `v`.
fn planar_cap(c: &Nc, outer: &[Nc], holes: &[Vec<Nc>], origin: Vec3, nrm: Vec3, v: Vec3) -> Geo {
    // The plane: a square round the outline in its plane, a little larger.
    let f = Frame::new(origin, nrm, [1.0, 0.0, 0.0]);
    let local: Vec<Vec3> = along(c, 128).iter().map(|p| f.local(*p)).collect();
    let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for p in &local {
        (x0, x1, y0, y1) = (x0.min(p[0]), x1.max(p[0]), y0.min(p[1]), y1.max(p[1]));
    }
    let m = 0.05 * (x1 - x0).max(y1 - y0);
    let (x0, x1, y0, y1) = (x0 - m, x1 + m, y0 - m, y1 + m);
    let corner = |x: f64, y: f64| add(f.point([x, y, 0.0]), v);
    let plane = Geo::Surface {
        degree: [1, 1],
        size: [2, 2],
        points: vec![corner(x0, y0), corner(x0, y1), corner(x1, y0), corner(x1, y1)],
        weights: Vec::new(),
        knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
    };
    let ring = |cs: &[Nc]| -> Vec<Geo> { cs.iter().map(|c| moved(c, v).to_geo()).collect() };
    let mut loops = vec![ring(outer)];
    loops.extend(holes.iter().map(|h| ring(h)));
    Geo::Trimmed { surface: Box::new(plane), loops, display: None }
}

/// Planar faces of closed planar curves (PlanarSrf): one trimmed face per outline, the
/// closed curves inside it in its plane as holes. Open or non-planar curves are left out.
pub fn planar_faces(curves: &[Nc]) -> Vec<Geo> {
    let (planes, groups) = nested(curves);
    groups
        .into_iter()
        .map(|(i, holes)| {
            let (origin, nrm) = planes[i].unwrap();
            let holes: Vec<&Nc> = holes.iter().map(|&j| &curves[j]).collect();
            planar_face(&curves[i], &holes, origin, nrm, [0.0; 3])
        })
        .collect()
}

/// Extrusions of curves from offset `lo` to `hi`: one surface per curve, and with `solid`
/// every closed planar curve (with the closed curves inside it in its plane as holes) is
/// capped at both ends into a [`Geo::Brep`] solid. A closed curve inside another is a hole.
pub fn extruded(curves: &[Nc], lo: Vec3, hi: Vec3, solid: bool) -> Vec<Geo> {
    let (planes, groups) = if solid { nested(curves) } else { (vec![None; curves.len()], Vec::new()) };
    let mut out = Vec::new();
    for (i, c) in curves.iter().enumerate() {
        if planes[i].is_none() {
            // Rhino's normal: out of a closed curve drawn counter-clockwise and extruded up.
            out.push(along_then_up(c, lo, hi));
        }
    }
    for (i, holes) in groups {
        let c = &curves[i];
        let (origin, nrm) = planes[i].unwrap();
        let holes: Vec<&Nc> = holes.iter().map(|&j| &curves[j]).collect();
        // A wall per smooth piece of the outlines, corners between them; the caps stand on the
        // same pieces.
        let outer = c.smooth_pieces();
        let inner: Vec<Vec<Nc>> = holes.iter().map(|h| h.smooth_pieces()).collect();
        let mut faces: Vec<Geo> = outer.iter().chain(inner.iter().flatten()).map(|w| swept(w, lo, hi)).collect();
        faces.push(planar_cap(c, &outer, &inner, origin, nrm, lo));
        faces.push(planar_cap(c, &outer, &inner, origin, nrm, hi));
        // What a build without the B-Rep kernel shows: the same prism as a mesh.
        let hole_pts: Vec<Vec<Vec3>> = holes.iter().map(|h| along_spans(h, 8).iter().map(|p| add(*p, lo)).collect()).collect();
        let outline: Vec<Vec3> = along_spans(c, 8).iter().map(|p| add(*p, lo)).collect();
        let display = shapes::prism(&outline, &hole_pts, sub(hi, lo)).map(|m| Box::new(m.geo("Extrusion", None, None)));
        out.push(Geo::Brep { faces, solid: true, display });
    }
    out
}

// ---- blends, fillets, chamfers ---------------------------------------------------------------

/// The edge of a surface (s or t at 0 or 1) nearest to `p`: (dir, at).
fn nearest_edge(s: &Srf, p: Vec3) -> (usize, f64) {
    let mut best = (f64::MAX, 0, 0.0);
    for (dir, at) in [(0, 0.0), (0, 1.0), (1, 0.0), (1, 1.0)] {
        let d = (0..=16)
            .map(|k| {
                let t = k as f64 / 16.0;
                if dir == 0 {
                    s.at_st(at, t)
                } else {
                    s.at_st(t, at)
                }
            })
            .map(|q| dist(q, p))
            .fold(f64::MAX, f64::min);
        if d < best.0 {
            best = (d, dir, at);
        }
    }
    (best.1, best.2)
}

/// Points along an edge and the cross-boundary direction (outward) there.
fn edge_rows(s: &Srf, dir: usize, at: f64, n: usize) -> (Vec<Vec3>, Vec<Vec3>) {
    let h = 1e-3;
    let inner = if at > 0.5 { at - h } else { at + h };
    (0..n)
        .map(|k| {
            let t = k as f64 / (n - 1) as f64;
            let (p, q) = if dir == 0 {
                (s.at_st(at, t), s.at_st(inner, t))
            } else {
                (s.at_st(t, at), s.at_st(t, inner))
            };
            (p, unit(sub(p, q)))
        })
        .unzip()
}

/// An edge picked for Blend Surface or Match Surface.
#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
struct PickedEdge {
    id: String,
    /// A whole edge of an untrimmed surface: the direction that ends there, at its far end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    whole: Option<(usize, bool)>,
    /// Trim edges in the order they run: face, outline and curve in it, turned round.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parts: Vec<([usize; 3], bool)>,
    /// The same edge on the face behind it, when the click lies on both faces alike.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    other: Vec<([usize; 3], bool)>,
}

/// The faces of an object with the outlines the picked edges are named by.
fn faces_of(s: &Selected) -> Option<Vec<Geo>> {
    om9_addon_geom::edges::faces(s.exact.as_ref()?)
}

impl PickedEdge {
    fn side<'a>(&self, s: &'a Selected, faces: &'a [Geo]) -> Result<om9_addon_geom::blendsrf::Side<'a>, String> {
        use om9_addon_geom::blendsrf::{Edge, Side, Trim};
        use om9_addon_geom::exact::Nc;
        if let Some((dir, at_end)) = self.whole {
            return Side::whole(s.exact.as_ref().ok_or("not a NURBS surface")?, Edge { dir, at_end });
        }
        let parts = self.parts.iter().map(|([i, j, k], back)| {
            let face = faces.get(*i)?;
            let Geo::Trimmed { loops, .. } = face else { return None };
            let c = Nc::from_geo(loops.get(*j)?.get(*k)?)?;
            Some((face, if *back { c.reversed() } else { c }))
        }).collect::<Option<Vec<_>>>().ok_or("the edge is gone")?;
        Ok(Side::Trim(Trim::new(&parts)?))
    }
}

/// The trim edge a click means, with the edges it runs on into smoothly when `chain`.
fn trim_edge(s: &Selected, at: Vec3, chain: bool) -> Option<(f64, PickedEdge)> {
    use om9_addon_geom::edges;
    use om9_addon_geom::exact::Nc;
    let faces = faces_of(s)?;
    let mut all = edges::edges(&faces);
    // The seam of a round face is no edge.
    all.retain(|x| !(x.uses.len() == 2 && x.uses[0][0] == x.uses[1][0]));
    // An open edge before a joined one that lies as near.
    let far = |i: usize| { let c = &all[i].curve; dist(c.eval(c.closest(at)), at) + if all[i].uses.len() > 1 { 0.05 } else { 0.0 } };
    let first = (0..all.len()).min_by(|a, b| far(*a).total_cmp(&far(*b)))?;
    // A joined edge belongs to two faces: the one that was clicked.
    let off = |u: &[usize; 3]| match &faces[u[0]] {
        Geo::Trimmed { surface, .. } => Srf::of(surface).map_or(f64::MAX, |f| { let q = f.closest_st(at); dist(f.at_st(q.0, q.1), at) }),
        _ => f64::MAX,
    };
    let mut uses = all[first].uses.clone();
    uses.sort_by(|a, b| off(a).total_cmp(&off(b)));
    let mut run = vec![(first, false)];
    if chain {
        let ends = |(i, back): (usize, bool), end: bool| -> (Vec3, Vec3) {
            let c: Nc = if back { all[i].curve.reversed() } else { all[i].curve.clone() };
            let (lo, hi) = edges::domain(&c);
            let h = (hi - lo) * 1e-4;
            if end { (c.end(), unit(sub(c.end(), c.eval(hi - h)))) } else { (c.start(), unit(sub(c.eval(lo + h), c.start()))) }
        };
        for forward in [true, false] {
            loop {
                let at = ends(if forward { run[run.len() - 1] } else { run[0] }, forward);
                let next = (0..all.len()).filter(|i| run.iter().all(|r| r.0 != *i) && all[*i].uses.len() == all[first].uses.len())
                    .flat_map(|i| [(i, false), (i, true)])
                    .find(|&x| { let e = ends(x, !forward); dist(e.0, at.0) < 5e-3 && dot(e.1, at.1) > 0.9995 });
                match next { Some(x) if forward => run.push(x), Some(x) => run.insert(0, x), None => break }
            }
        }
    }
    let parts = |use_: usize| run.iter().map(|&(i, back)| {
        // The outline may write the shared edge the other way round.
        let u = if i == first { uses[use_] } else { all[i].uses[0] };
        let Geo::Trimmed { loops, .. } = &faces[u[0]] else { return None };
        let c = Nc::from_geo(&loops[u[1]][u[2]])?;
        let turned = dist(c.start(), all[i].curve.start()) + dist(c.end(), all[i].curve.end()) > dist(c.start(), all[i].curve.end()) + dist(c.end(), all[i].curve.start()) + 1e-9;
        Some((u, back != turned))
    }).collect::<Option<Vec<_>>>();
    let other = if run.len() == 1 && uses.len() == 2 && (off(&uses[1]) - off(&uses[0])).abs() < 1e-3 { parts(1).unwrap_or_default() } else { Vec::new() };
    Some((far(first), PickedEdge { id: s.id.clone(), whole: None, parts: parts(0)?, other }))
}

/// An edge clicked right on it lies on two faces: take the one that runs on toward the other
/// edge.
fn settle_faces(e: &Event, edges: &mut [PickedEdge]) {
    let [a, b] = edges else { return };
    if a.other.is_empty() && b.other.is_empty() { return; }
    let look = |x: &PickedEdge| -> Option<(Vec3, Vec3)> {
        let s = e.selection.iter().find(|s| s.id == x.id)?;
        let faces = faces_of(s).unwrap_or_default();
        let (p, d) = x.side(s, &faces).ok()?.crossing_n(0.5);
        Some((p, unit(d[0])))
    };
    let turn = |x: &mut PickedEdge, to: Vec3| {
        let behind = PickedEdge { parts: std::mem::take(&mut x.other), other: Vec::new(), ..x.clone() };
        if behind.parts.is_empty() { return; }
        let toward = |x: &PickedEdge| look(x).map_or(-2.0, |(p, d)| dot(d, unit(sub(to, p))));
        if toward(&behind) > toward(x) + 1e-6 { *x = behind; }
    };
    let (Some(pa), Some(pb)) = (look(a), look(b)) else { return };
    turn(a, pb.0);
    turn(b, pa.0);
}

/// Two surface edges picked by clicks near them (Rhino's edge picks): surfaces picked before
/// the command give their facing edges. `Err` is the prompt to show; `Ok(true)` when the
/// second edge was picked by this very input. `untrimmed`: the first must be a whole edge.
fn pick_two_edges(e: &Event, edges: &mut Vec<PickedEdge>, prompts: [&str; 2], chain: bool, untrimmed: bool) -> Result<bool, (String, Want)> {
    let whole = |s: &Selected| matches!(s.exact, Some(Geo::Surface { .. }));
    let surfaces: Vec<&Selected> = e.selection.iter().filter(|s| matches!(s.exact, Some(Geo::Surface { .. } | Geo::Trimmed { .. } | Geo::Brep { .. }))).collect();
    let mut entering = false;
    // Two surfaces picked before the command: their facing edges (nearest edge middles).
    if (matches!(e.input, Input::Start) || e.state.is_null()) && surfaces.len() == 2 {
        let places = |s: &Selected| -> Vec<(Vec3, PickedEdge)> {
            if let (true, Some(f)) = (whole(s), s.exact.as_ref().and_then(Srf::of)) {
                return [(0, 0.0), (0, 1.0), (1, 0.0), (1, 1.0)].into_iter().map(|(dir, at)| (if dir == 0 { f.at_st(at, 0.5) } else { f.at_st(0.5, at) },
                    PickedEdge { id: s.id.clone(), whole: Some((dir, at > 0.5)), parts: Vec::new(), other: Vec::new() })).collect();
            }
            let all = faces_of(s).map(|f| om9_addon_geom::edges::edges(&f)).unwrap_or_default();
            all.iter().filter(|x| x.uses.len() == 1).take(400).filter_map(|x| {
                let (lo, hi) = om9_addon_geom::edges::domain(&x.curve);
                let m = x.curve.eval((lo + hi) / 2.0);
                Some((m, trim_edge(s, m, chain)?.1))
            }).collect()
        };
        let (pa, pb) = (places(surfaces[0]), places(surfaces[1]));
        let best = pa.iter().flat_map(|a| pb.iter().map(move |b| (dist(a.0, b.0), a, b))).min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, a, b)) = best.filter(|_| !untrimmed || whole(surfaces[0])) {
            *edges = vec![a.1.clone(), b.1.clone()];
        }
    }
    if edges.len() < 2 {
        // The edge nearest the click, on the surface it landed on.
        let at = match &e.input {
            Input::Point { point } => Some(*point),
            Input::Selection => e.pick,
            _ => None,
        };
        if let Some(p) = at {
            let mut best: Option<(f64, PickedEdge)> = None;
            for s in &surfaces {
                let used = if edges.iter().any(|x| x.id == s.id) { 1e3 } else { 0.0 };
                // Off by the display mesh at most, a click names its surface; on two at once
                // (a shared edge) the one not picked yet.
                let (d, edge) = if let (true, Some(f)) = (whole(s), s.exact.as_ref().and_then(Srf::of)) {
                    let (dir, at) = nearest_edge(&f, p);
                    let q = f.closest_st(p);
                    let edge = f.at_st(if dir == 0 { at } else { q.0 }, if dir == 0 { q.1 } else { at });
                    let miss = dist(p, f.at_st(q.0, q.1));
                    ((miss * 20.0).round() * 1e6 + used + dist(p, edge), PickedEdge { id: s.id.clone(), whole: Some((dir, at > 0.5)), parts: Vec::new(), other: Vec::new() })
                } else {
                    if untrimmed && edges.is_empty() { continue; }
                    let Some((near, edge)) = trim_edge(s, p, chain) else { continue };
                    let miss = faces_of(s).unwrap_or_default().iter().filter_map(|f| match f { Geo::Trimmed { surface, .. } => Srf::of(surface).map(|f| { let q = f.closest_st(p); dist(p, f.at_st(q.0, q.1)) }), _ => None }).fold(f64::MAX, f64::min);
                    ((miss * 20.0).round() * 1e6 + used + near, edge)
                };
                if best.as_ref().is_none_or(|b| d < b.0) {
                    best = Some((d, edge));
                }
            }
            if let Some((_, edge)) = best && !edges.contains(&edge) {
                edges.push(edge);
                entering = edges.len() == 2;
                settle_faces(e, edges);
            }
        }
        if edges.len() < 2 {
            let prompt = if edges.is_empty() { prompts[0] } else { prompts[1] };
            // A surface chosen without a place on it: which of its edges is still to be said.
            let loose = surfaces.iter().any(|s| edges.iter().all(|x| x.id != s.id));
            return Err((prompt.to_owned(), if loose { Want::Point } else { Want::Objects }));
        }
    }
    Ok(entering)
}

/// VariableOffsetSrf command state.
#[derive(Serialize, Deserialize, Default, Clone)]
struct VarOffsetState {
    #[serde(default)]
    link: bool,
    /// Handles: place on the surface (normalised u, v) and distance.
    handles: Vec<((f64, f64), f64)>,
    mode: Option<String>,
    editing: usize,
    flip: Option<bool>,
}

/// Rhino 5 VariableOffsetSrf: Select surface, then the handles — one at each corner; click
/// near one to type its distance, AddHandle for one at a point, SetAll, Flip — with a
/// preview; Enter creates.
fn variable_offset(e: &Event) -> Reply {
    let label = "Variable Offset Surface";
    let mut st: VarOffsetState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    if matches!(e.input, Input::Start) {
        st = VarOffsetState::default();
    }
    let save = |st: &VarOffsetState| serde_json::to_value(st).unwrap_or(Value::Null);
    let ss = nurbs_surfaces(e);
    let Some((sel, f)) = ss.first() else {
        if !meshes(e).is_empty() {
            return offset(e);
        }
        return Reply::ask("Select surface to offset", save(&st)).want(Want::Objects);
    };
    if st.handles.is_empty() {
        let d = e.number("os_distance", 1.0);
        let c = [d, e.number("os_d10", d), e.number("os_d01", d), e.number("os_d11", d)];
        st.handles = vec![((0.0, 0.0), c[0]), ((1.0, 0.0), c[1]), ((0.0, 1.0), c[2]), ((1.0, 1.0), c[3])];
    }
    let flip = st.flip.unwrap_or_else(|| e.flag("os_flip", false));
    let mut error = None;
    let grip = interaction::grip(e, 2 * st.handles.len());
    let finish = matches!(e.input,Input::Enter) && !matches!(st.mode.as_deref(),Some("SetAll" | "CopyHandle" | "CopyTo" | "AddHandle" | "RemoveHandle"));
    match &e.input {
        Input::Option { name, .. } if name == "UnlinkHandles" => st.link = false,
        Input::Option { name, value } if name == "LinkHandles" =>
            st.link = value.as_deref().is_none_or(|v| v.eq_ignore_ascii_case("yes")),
        Input::Option { name, .. } if matches!(name.as_str(), "CopyHandle" | "RemoveHandle") => st.mode = Some(name.clone()),
        Input::Hover { point } | Input::Point { point } if grip.is_some() => {
            let k = grip.unwrap();
            let i = k / 2;
            let ((u,v), old) = st.handles[i];
            if e.flag("_surface_click", false) {
                st.editing = i;
                st.mode = Some("Edit".into());
            } else if k % 2 == 0 && i >= 4 {
                st.handles[i].0 = f.closest_st(*point);
            } else {
                let d = dot(sub(*point, f.at_st(u,v)), f.normal_st(u,v)) * if flip { -1. } else { 1. };
                if st.link {
                    for h in &mut st.handles { h.1 += d-old; }
                } else { st.handles[i].1 = d; }
            }
        }
        Input::Option { name, value } if name.eq_ignore_ascii_case("Flip") => {
            st.flip = Some(match value.as_deref() {
                Some(v) => v.eq_ignore_ascii_case("yes"),
                None => !flip,
            })
        }
        Input::Option { name, .. } if name.eq_ignore_ascii_case("SetAll") => st.mode = Some("SetAll".into()),
        Input::Option { name, .. } if name.eq_ignore_ascii_case("AddHandle") => st.mode = Some("AddHandle".into()),
        Input::Point { point } => {
            let (a, b) = f.closest_st(*point);
            if st.mode.as_deref() == Some("CopyTo") {
                let d = st.handles[st.editing].1;
                st.handles.push(((a,b),d));
                st.mode = None;
            } else if st.mode.as_deref() == Some("AddHandle") {
                st.mode = Some("Edit".into());
                let now = st.handles.iter().map(|h| h.1).sum::<f64>() / st.handles.len() as f64;
                st.handles.push(((a, b), now));
                st.editing = st.handles.len() - 1;
            } else {
                st.editing = (0..st.handles.len())
                    .min_by(|x, y| {
                        let d = |i: usize| (st.handles[i].0.0 - a).powi(2) + (st.handles[i].0.1 - b).powi(2);
                        d(*x).total_cmp(&d(*y))
                    })
                    .unwrap_or(0);
                match st.mode.as_deref() {
                    Some("CopyHandle") => st.mode = Some("CopyTo".into()),
                    Some("RemoveHandle") => {
                        if st.editing < 4 { error = Some("corner handles cannot be removed".into()); }
                        else { st.handles.remove(st.editing); }
                        st.editing = 0;
                        st.mode = None;
                    }
                    _ => st.mode = Some("Edit".into()),
                }
            }
        }
        Input::Text { text } if st.mode.is_some() => match text.trim().replace(',', ".").parse::<f64>() {
            Ok(v) => {
                if st.mode.as_deref() == Some("SetAll") || st.link {
                    st.handles.iter_mut().for_each(|h| h.1 = v);
                } else {
                    let i = st.editing.min(st.handles.len() - 1);
                    st.handles[i].1 = v;
                }
                st.mode = None;
            }
            Err(_) => error = Some(format!("{text}: type a number")),
        },
        Input::Enter if st.mode.is_some() => st.mode = None,
        _ => {}
    }
    let flip = st.flip.unwrap_or(flip);
    let tol = match e.number("os_tolerance", 0.0) {
        t if t > 0.0 => t,
        _ => e.number("sw_tolerance", 0.001).max(1e-6),
    };
    let make = || {
        let h: Vec<((f64, f64), f64)> = st.handles.iter().map(|(p, d)| (*p, if flip { -d } else { *d })).collect();
        om9_addon_geom::offset::variable_offset(sel.exact.as_ref().unwrap(), &h, tol)
    };
    if finish && st.mode.is_none() {
        return match make() {
            Ok(o) => Reply::finish(vec![o.geo]).say(format!("{label}: {} handles, within {} mm", st.handles.len(), fmt(tol))),
            Err(why) => Reply::ask("Select edge point to adjust. Press Enter when done", save(&st)).want(Want::Point).refuse(format!("{label}: {why}")),
        };
    }
    let prompt = match st.mode.as_deref() {
        Some("SetAll") => "Distance for all handles".to_owned(),
        Some("AddHandle") => "Point on the surface for the new handle".to_owned(),
        Some("CopyHandle") => "Select handle to copy".into(),
        Some("CopyTo") => "Point on the surface for the copy".into(),
        Some("RemoveHandle") => "Select handle to remove".into(),
        Some(_) => format!("Distance <{}>", fmt(st.handles[st.editing.min(st.handles.len() - 1)].1)),
        None => "Select edge point to adjust. Press Enter when done".to_owned(),
    };
    let want = if matches!(st.mode.as_deref(), Some("SetAll") | Some("Edit")) { Want::Number } else { Want::Point };
    let mut r = Reply::ask(prompt, save(&st)).want(want).with_options(vec![
        OptionToken::action("SetAll"),
        OptionToken::action("AddHandle"),
        OptionToken::toggle("Flip", flip),
        OptionToken::action("CopyHandle"),
        OptionToken::action(if st.link { "UnlinkHandles" } else { "LinkHandles" }),
    ]);
    if st.handles.len() > 4 { r.options.push(OptionToken::action("RemoveHandle")); }
    if e.flag("_surface_interactive", false) && st.mode.is_none() {
        for &((u,v),d) in &st.handles {
            let start = f.at_st(u,v);
            let end = add(start, scale(f.normal_st(u,v), if flip { -d } else { d }));
            interaction::pair(&mut r, start, end);
        }
    }
    match make() {
        Ok(o) => r = r.preview(vec![o.geo]),
        Err(why) => error = error.or(Some(why)),
    }
    match error {
        Some(why) => r.refuse(format!("{label}: {why}")),
        None => r,
    }
}

/// VariableFilletSrf / VariableChamferSrf command state.
#[derive(Serialize, Deserialize, Default, Clone)]
struct VarFilletState {
    first: Option<(String, Vec3)>,
    second: Option<(String, Vec3)>,
    /// Handles: place along the edge (0..1), radius or first distance, second distance.
    handles: Vec<(f64, f64, f64)>,
    /// What the next input sets: "SetAll", "AddHandle", "AddValue", or "Edit".
    mode: Option<String>,
    /// The handle being edited.
    editing: usize,
    trim: Option<bool>,
    /// RailType (VariableFilletSrf): RollingBall, DistFromEdge or DistBetweenRails.
    #[serde(default)]
    rail: Option<String>,
    /// LinkHandles: a value set on one handle is set on all.
    #[serde(default)]
    link: bool,
    /// FromTwoPoints: the first point picked (the value is the distance to the second).
    #[serde(default)]
    from_two: Option<Vec<Vec3>>,
}

/// Rhino 5 VariableFilletSrf / VariableChamferSrf: the two surfaces (clicks on the sides
/// kept), then the handles — one at each end of the edge; click near one to type its
/// value, AddHandle to add one at a point, SetAll for all — with a preview; Enter creates.
fn variable_fillet(e: &Event) -> Reply {
    use om9_addon_geom::fillet;
    let chamfer = e.command == VAR_CHAMFER;
    let blending = e.command == VAR_BLEND;
    let label = if chamfer {
        "Variable Chamfer Surfaces"
    } else if blending {
        "Variable Blend Surfaces"
    } else {
        "Variable Fillet Surfaces"
    };
    let noun = if chamfer { "chamfer" } else if blending { "blend" } else { "fillet" };
    let mut st: VarFilletState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    if matches!(e.input, Input::Start) {
        st = VarFilletState::default();
    }
    let save = |st: &VarFilletState| serde_json::to_value(st).unwrap_or(Value::Null);
    let surfaces: Vec<&Selected> = e.selection.iter().filter(|s| matches!(s.exact, Some(Geo::Surface { .. }))).collect();
    // Meshes (no exact surface): the mesh fillet / chamfer / blend with start and end values.
    if surfaces.is_empty() && (blending || !e.selection.iter().any(faced)) && !meshes(e).is_empty() && st.first.is_none() {
        return if blending { blend(e) } else { fillet(e) };
    }
    let center = |s: &Selected| Srf::of(s.exact.as_ref().unwrap()).map_or(s.bbox[0], |f| f.at_st(0.5, 0.5));
    let trim = st.trim.unwrap_or_else(|| e.flag("fs_trim", true));
    // 1. The surfaces (preselected ones: their middles as the kept sides).
    if st.second.is_none() {
        let started = matches!(e.input, Input::Start);
        let hit = clicked(e).filter(|_| !blending);
        let mut same = None;
        if let Some((id, at)) = &hit {
            match &st.first {
                None => st.first = Some((id.clone(), *at)),
                Some((first, at1)) => match side_of(e, first, *at1).zip(side_of(e, id, *at)).map(|(a, b)| two_faces(&a, &b)) {
                    Some(Ok(())) => st.second = Some((id.clone(), *at)),
                    Some(Err(why)) => same = Some(format!("{label}: {why}")),
                    None => same = Some(format!("{label}: select two surfaces")),
                },
            }
        }
        for s in surfaces.iter().filter(|_| hit.is_none()) {
            let at = if started { center(s) } else { e.pick.unwrap_or_else(|| center(s)) };
            if st.first.is_none() {
                st.first = Some((s.id.clone(), at));
            } else if st.first.as_ref().is_some_and(|f| f.0 != s.id) && st.second.is_none() {
                st.second = Some((s.id.clone(), at));
            }
        }
        if st.second.is_none() {
            let prompt = if st.first.is_none() { format!("Select first surface to {noun}") } else { format!("Select second surface to {noun}") };
            let key = if chamfer { "Distance" } else { "Radius" };
            let mut error = same;
            match &e.input {
                Input::Option {name, value: None} if name == key => st.mode = Some("Initial".into()),
                Input::Option {value:Some(text), ..} | Input::Text{text} => {
                    match om9_addon_abi::session::parse_number(text).filter(|d| *d>0. && d.is_finite()) {
                        Some(d) => {
                            st.handles = vec![(0.,d,d),(1.,d,d)];
                            st.mode=None;
                        }
                        None=>error=Some("Enter a positive value".to_owned()),
                    }
                }
                Input::Enter if st.mode.as_deref()==Some("Initial") => st.mode=None,
                _=>{}
            }
            let pending=st.mode.as_deref()==Some("Initial");
            let d=st.handles.first().map(|h|h.1).unwrap_or_else(|| e.number(if chamfer {"cs_distance"} else {"fs_radius"},1.));
            let mut r=Reply::ask(if pending {format!("{key} <{}>",fmt(d))} else {prompt},save(&st))
                .want(if pending {Want::Number} else {Want::Objects}).with_options(vec![OptionToken::number(key,Some(d))]);
            if !blending && !pending { r.pick = vec!["face".into()]; }
            r.error=error;
            return r;
        }
    }
    let ((ia, k1), (ib, k2)) = (st.first.clone().unwrap(), st.second.clone().unwrap());
    let (Some(a), Some(b)) = (side_of(e, &ia, k1), side_of(e, &ib, k2)) else {
        let mut r = Reply::ask(format!("Select first surface to {noun}"), save(&VarFilletState::default())).want(Want::Objects);
        if !blending { r.pick = vec!["face".into()]; }
        return r;
    };
    // Two faces of one solid: the edge between them, the one nearest to the clicks.
    let edge = between(e, &a, &b).into_iter().map(|c| {
        let far = |p: Vec3| dist(c.eval(c.closest(p)), p);
        (far(k1) + far(k2), c)
    }).min_by(|x, y| x.0.total_cmp(&y.0)).map(|x| Way::of(&x.1));
    let plain = a.face.is_none() && b.face.is_none();
    let (g1, g2) = (&a.surface, &b.surface);
    let place_at = |p: Vec3| match &edge { Some(w) => Ok(w.place(p)), None => fillet::place_on_intersection(g1, g2, p) };
    if st.handles.is_empty() {
        let (r0, r1) = if chamfer {
            (e.number("cs_distance", 1.0), e.number("cs_end_distance", e.number("cs_distance", 1.0)))
        } else {
            (e.number("fs_radius", 1.0), e.number("fs_end_radius", e.number("fs_radius", 1.0)))
        };
        st.handles = vec![(0.0, r0, r0), (1.0, r1, r1)];
    }
    // 2. The handles.
    let values = |t: &str| -> Option<(f64, f64)> {
        let v: Vec<f64> = t.split([',', ' ', ';']).filter(|x| !x.is_empty()).filter_map(|x| x.parse::<f64>().ok()).collect();
        match v.as_slice() {
            [x] if *x > 0.0 => Some((*x, *x)),
            [x, y] if *x > 0.0 && *y > 0.0 => Some((*x, *y)),
            _ => None,
        }
    };
    let mut error = None;
    let rail = st.rail.clone().unwrap_or_else(|| e.text("vf_rail_type", "RollingBall").to_owned());
    // A value (typed, or the distance between two points) for the handle being set.
    let apply = |st: &mut VarFilletState, x: f64, y: f64| {
        if st.mode.as_deref() == Some("SetAll") || st.link {
            st.handles.iter_mut().for_each(|h| (h.1, h.2) = (x, y));
        } else {
            let i = st.editing.min(st.handles.len() - 1);
            let h = &mut st.handles[i];
            (h.1, h.2) = (x, y);
        }
        st.mode = None;
        st.from_two = None;
    };
    let nearest = |st: &VarFilletState, place: f64| {
        (0..st.handles.len()).min_by(|x, y| (st.handles[*x].0 - place).abs().total_cmp(&(st.handles[*y].0 - place).abs())).unwrap_or(0)
    };
    let finish = matches!(e.input,Input::Enter) && st.from_two.is_none() && matches!(st.mode.as_deref(),None | Some("Edit"));
    let grip = interaction::grip(e, 2 * st.handles.len());
    let origins = |s: &VarFilletState| match &edge {
        Some(w) => Ok(s.handles.iter().map(|h| w.at(h.0)).collect::<Vec<_>>()),
        None => fillet::handle_origins(g1,g2,&s.handles.iter().map(|h| h.0).collect::<Vec<_>>()),
    };
    match &e.input {
        Input::Hover { point } | Input::Point { point } if grip.is_some() => {
            let k = grip.unwrap();
            st.editing = k/2;
            if e.flag("_surface_click", false) {
                st.mode = Some("Edit".into());
            } else if k % 2 == 0 && st.editing >= 2 {
                match place_at(*point) {
                    Ok(t) => st.handles[st.editing].0 = t.clamp(1e-6,1.-1e-6),
                    Err(why) => error = Some(why),
                }
            } else if let Ok(pts) = origins(&st) {
                let radius = dist(pts[st.editing],*point);
                if radius > 1e-8 { apply(&mut st, radius, radius); }
            }
        }
        Input::Option { name, value } if name.eq_ignore_ascii_case("RailType") && !chamfer && !blending => {
            st.rail = Some(value.clone().unwrap_or_else(|| {
                let all = ["RollingBall", "DistFromEdge", "DistBetweenRails"];
                let i = all.iter().position(|r| r.eq_ignore_ascii_case(&rail)).unwrap_or(0);
                all[(i + 1) % 3].to_owned()
            }));
        }
        Input::Option { name, value } if name.eq_ignore_ascii_case("LinkHandles") => {
            st.link = match value.as_deref() {
                Some(v) => v.eq_ignore_ascii_case("yes"),
                None => !st.link,
            };
        }
        Input::Option { name, .. } if name.eq_ignore_ascii_case("CopyHandle") => st.mode = Some("CopyHandle".into()),
        Input::Option { name, .. } if name.eq_ignore_ascii_case("RemoveHandle") => st.mode = Some("RemoveHandle".into()),
        Input::Option { name, .. } if name=="FromCurve" => {
            st.mode=Some(if st.mode.as_deref()==Some("SetAll") {"CurveAll"} else {"Curve"}.into());
        }
        Input::Selection if matches!(st.mode.as_deref(),Some("Curve" | "CurveAll")) => {
            let radius = curves(e).last().and_then(|c| interaction::radius_at(c, e.pick));
            if let Some(d) = radius {
                if st.mode.as_deref()==Some("CurveAll") { st.mode=Some("SetAll".into()); }
                apply(&mut st,d,d);
            } else {error=Some("Pick a curved segment".into());}
        }
        Input::Option { name, .. } if name.eq_ignore_ascii_case("FromTwoPoints") && matches!(st.mode.as_deref(), Some("SetAll") | Some("Edit")) => {
            st.from_two = Some(Vec::new());
        }
        Input::Point { point } if st.from_two.is_some() => {
            let mut pts = st.from_two.take().unwrap_or_default();
            pts.push(*point);
            if pts.len() == 2 {
                let d = dist(pts[0], pts[1]);
                if d > 0.0 {
                    apply(&mut st, d, d);
                } else {
                    error = Some("the two points are the same".to_owned());
                }
            } else {
                st.from_two = Some(pts);
            }
        }
        Input::Point { point } if matches!(st.mode.as_deref(), Some("CopyHandle") | Some("CopyTo") | Some("RemoveHandle")) => match place_at(*point) {
            Ok(place) => match st.mode.as_deref() {
                Some("CopyHandle") => {
                    st.editing = nearest(&st, place);
                    st.mode = Some("CopyTo".into());
                }
                Some("CopyTo") => {
                    let src = st.handles[st.editing.min(st.handles.len() - 1)];
                    st.handles.push((place, src.1, src.2));
                    st.editing = st.handles.len() - 1;
                    st.mode = None;
                }
                _ => {
                    let i = nearest(&st, place);
                    // The end handles of an open edge stay (as in Rhino).
                    if st.handles[i].0 <= 1e-9 || st.handles[i].0 >= 1.0 - 1e-9 {
                        error = Some("the end handles cannot be removed".to_owned());
                    } else {
                        st.handles.remove(i);
                        st.editing = 0;
                    }
                    st.mode = None;
                }
            },
            Err(why) => error = Some(why),
        },
        Input::Option { name, value } if name.eq_ignore_ascii_case("Trim") => {
            st.trim = Some(match value.as_deref() {
                Some(v) => v.eq_ignore_ascii_case("yes"),
                None => !trim,
            });
        }
        Input::Option { name, .. } if name.eq_ignore_ascii_case("SetAll") => st.mode = Some("SetAll".into()),
        Input::Option { name, .. } if name.eq_ignore_ascii_case("AddHandle") => st.mode = Some("AddHandle".into()),
        Input::Point { point } => match place_at(*point) {
            Ok(place) => {
                if st.mode.as_deref() == Some("AddHandle") {
                    let (v1, v2) = (fillet_profile(&st.handles, place, 1), fillet_profile(&st.handles, place, 2));
                    st.handles.push((place, v1, v2));
                    st.editing = st.handles.len() - 1;
                } else {
                    st.editing = (0..st.handles.len())
                        .min_by(|x, y| (st.handles[*x].0 - place).abs().total_cmp(&(st.handles[*y].0 - place).abs()))
                        .unwrap_or(0);
                }
                st.mode = Some("Edit".into());
            }
            Err(why) => error = Some(why),
        },
        Input::Text { text } if st.mode.is_some() => match values(text) {
            Some((x, y)) => apply(&mut st, x, y),
            None => error = Some(format!("{text}: type a number more than 0{}", if chamfer { " (or two: first,second)" } else { "" })),
        },
        Input::Enter if st.mode.is_some() => {
            st.mode = None;
            st.from_two = None;
        }
        _ => {}
    }
    let rail = st.rail.clone().unwrap_or(rail);
    let rail_kind = match rail.to_ascii_lowercase().as_str() {
        "distfromedge" => fillet::Rail::DistFromEdge,
        "distbetweenrails" => fillet::Rail::DistBetweenRails,
        _ => fillet::Rail::RollingBall,
    };
    let tol = e.number("sw_tolerance", 0.001).max(1e-6);
    let make = || -> Result<om9_addon_geom::sweep::Swept, String> {
        let h: Vec<(f64, f64)> = st.handles.iter().map(|h| (h.0, h.1)).collect();
        if chamfer {
            fillet::variable_chamfer(g1, g2, &st.handles, k1, k2, tol)
        } else if blending {
            fillet::variable_blend(g1, g2, &h, k1, k2, e.number("bl_bulge", 1.0).max(0.01), tol)
        } else {
            fillet::variable_fillet_rail(g1, g2, &h, k1, k2, rail_kind, tol)
        }
    };
    let show = |v: &(f64, f64, f64)| if chamfer { format!("{},{}", fmt(v.1), fmt(v.2)) } else { fmt(v.1) };
    if finish && st.mode.is_none() && error.is_none() && trim && let Some(way) = &edge {
        let level = st.handles.iter().all(|h| (h.1 - st.handles[0].1).abs() < 1e-9 && (h.2 - st.handles[0].2).abs() < 1e-9);
        let mut edit = SolidEdit { id: ia.clone(), ..Default::default() };
        let refused = if !chamfer && rail_kind != fillet::Rail::RollingBall {
            Some("on a solid only RailType=RollingBall works".to_owned())
        } else if chamfer && !level {
            match chamfer_wedge(e, &a, &b, way, &st.handles) {
                Ok(body) => { edit.cut.push(body); None }
                Err(why) => Some(why),
            }
        } else {
            let sizes = if level { &st.handles[..1] } else { &st.handles[..] };
            edit.edges.push(way.round(sizes, chamfer, a.at));
            None
        };
        if let Some(why) = refused {
            return Reply::ask("Select handle to edit. Press Enter when done", save(&st)).want(Want::Point).refuse(format!("{label}: {why}"));
        }
        let mut r = Reply::finish(Vec::new()).say(format!("{label}: {} handles", st.handles.len()));
        r.edits.push(edit);
        return r;
    }
    if finish && st.mode.is_none() && error.is_none() {
        return match make() {
            Ok(f) => {
                let mut r = Reply::finish(vec![f.geo()]).say(format!("{label}: {} handles", st.handles.len()));
                if trim && !plain {
                    r = r.say(format!("{label}: not trimmed: the faces do not share an edge"));
                } else if trim {
                    let edge = |k: usize| Nc {
                        degree: f.degree[0],
                        points: f.rows.iter().map(|row| if k == 0 { row[0] } else { row[row.len() - 1] }).collect(),
                        knots: f.knots[0].clone(),
                    };
                    let mut done = Vec::new();
                    for (id, g, curve, keep) in [(&ia, g1, edge(0), k1), (&ib, g2, edge(1), k2)] {
                        match om9_addon_geom::trimsides::trim_keeping(g, &curve, keep) {
                            Ok(t) => done.push(Replacement { id: id.clone(), geo: t }),
                            Err(why) => r = r.say(format!("{label}: not trimmed: {why}")),
                        }
                    }
                    if done.len() == 2 {
                        r.replace = done;
                    }
                }
                r
            }
            Err(why) => Reply::ask("Select handle to edit. Press Enter when done", save(&st)).want(Want::Point).refuse(format!("{label}: {why}")),
        };
    }
    let what = if chamfer {
        "Distances"
    } else if !blending && rail_kind != fillet::Rail::RollingBall {
        "Distance"
    } else {
        "Radius"
    };
    let prompt = match (st.mode.as_deref(), &st.from_two) {
        (_, Some(p)) if p.is_empty() => "First point".to_owned(),
        (_, Some(_)) => "Second point".to_owned(),
        (Some("Curve" | "CurveAll"), _) => "Pick a curve for the radius".into(),
        (Some("SetAll"), _) => format!("{what} for all handles"),
        (Some("AddHandle"), _) => "Point on the edge for the new handle".to_owned(),
        (Some("CopyHandle"), _) => "Select handle to copy".to_owned(),
        (Some("CopyTo"), _) => "Point on the edge for the copy".to_owned(),
        (Some("RemoveHandle"), _) => "Select handle to remove".to_owned(),
        (Some(_), _) => format!("{what} <{}>", show(&st.handles[st.editing.min(st.handles.len() - 1)])),
        (None, _) => "Select handle to edit. Press Enter when done".to_owned(),
    };
    let setting = matches!(st.mode.as_deref(), Some("SetAll") | Some("Edit")) && st.from_two.is_none();
    let want = if matches!(st.mode.as_deref(),Some("Curve" | "CurveAll")) {Want::Objects}
        else if setting { Want::Number } else { Want::Point };
    let mut options = Vec::new();
    if setting {
        options.push(OptionToken::action("FromCurve"));
        options.push(OptionToken::action("FromTwoPoints"));
    }
    options.extend([OptionToken::action("SetAll"), OptionToken::action("AddHandle"), OptionToken::action("CopyHandle")]);
    if st.handles.iter().any(|h| h.0 > 1e-9 && h.0 < 1.0 - 1e-9) {
        options.push(OptionToken::action("RemoveHandle"));
    }
    options.push(OptionToken::toggle("LinkHandles", st.link));
    if !chamfer && !blending {
        let shown = match rail_kind {
            fillet::Rail::DistFromEdge => "DistFromEdge",
            fillet::Rail::DistBetweenRails => "DistBetweenRails",
            fillet::Rail::RollingBall => "RollingBall",
        };
        options.push(OptionToken::choice("RailType", shown, &["DistFromEdge", "RollingBall", "DistBetweenRails"]));
    }
    options.push(OptionToken::toggle("Trim", trim));
    let mut r = Reply::ask(prompt, save(&st)).want(want).with_options(options);
    r.rubber_from = st.from_two.as_ref().and_then(|p| p.first().copied());
    if e.flag("_surface_interactive", false) && st.mode.is_none() && st.from_two.is_none()
        && let Ok(pts) = origins(&st) {
        for (p,h) in pts.into_iter().zip(&st.handles) {
            let dir = add(unit(sub(k1,p)),unit(sub(k2,p)));
            let dir = if norm(dir) < 1e-9 { e.plane.normal() } else { unit(dir) };
            interaction::pair(&mut r,p,add(p,scale(dir,h.1)));
        }
    }
    match make() {
        Ok(f) => r = r.preview(vec![f.geo()]),
        Err(_) if edge.is_some() && trim => {}
        Err(why) => error = error.or(Some(why)),
    }
    match error {
        Some(why) => r.refuse(format!("{label}: {why}")),
        None => r,
    }
}

/// The value of the handles at a place on the edge (`which`: first or second distance).
fn fillet_profile(handles: &[(f64, f64, f64)], place: f64, which: usize) -> f64 {
    let h: Vec<(f64, f64)> = handles.iter().map(|x| (x.0, if which == 1 { x.1 } else { x.2 })).collect();
    om9_addon_geom::fillet::profile(&h, place, false)
}

/// BlendSrf command state.
#[derive(Serialize, Deserialize, Default, Clone)]
struct BlendState {
    #[serde(default)]
    skew: [f64;2],
    edges: Vec<PickedEdge>,
    /// Follow the picked edge on into the edges it meets smoothly.
    #[serde(default)]
    chain: bool,
    flow: Value,
}

/// Rhino 5 BlendSrf: Select segment for first edge, Select segment for second edge (a click
/// near each), then the continuity at each end (Position / Tangency / Curvature) and the
/// bulges with a preview; Enter creates.
fn blend_srf(e: &Event) -> Reply {
    use om9_addon_geom::blendsrf::{self, Continuity};
    let label = "Blend Surface";
    let mut st: BlendState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    if matches!(e.input, Input::Start) {
        st = BlendState::default();
    }
    let save = |st: &BlendState| serde_json::to_value(st).unwrap_or(Value::Null);
    if let Input::Option { name, value } = &e.input && name.eq_ignore_ascii_case("AutoChain") && st.edges.len() < 2 {
        st.chain = value.as_ref().map_or(!st.chain, |v| v.eq_ignore_ascii_case("yes"));
    }
    let chain = OptionToken::toggle("AutoChain", st.chain);
    let entering = match pick_two_edges(e, &mut st.edges, ["Select segment for first edge", "Select segment for second edge"], st.chain, false) {
        Ok(entering) => entering,
        Err((prompt, want)) => return Reply::ask(prompt, save(&st)).want(want).with_options(vec![chain]),
    };
    let find = |id: &str| e.selection.iter().find(|s| s.id == id);
    let (Some(a), Some(b)) = (find(&st.edges[0].id), find(&st.edges[1].id)) else {
        return Reply::ask("Select segment for first edge", save(&BlendState::default())).want(Want::Objects);
    };
    let cont = |k: &str| match e.text(k, "curvature") {
        "position" => "Position",
        "tangency" => "Tangency",
        "g3" => "G3",
        "g4" => "G4",
        _ => "Curvature",
    };
    let kinds = ["Position", "Tangency", "Curvature", "G3", "G4"];
    let flow = Flow::new(label)
        .no_selection()
        .plain()
        .confirm("Press Enter to create the blend, or change an option")
        .choice("Continuity1", &kinds, cont("bl_continuity1"))
        .choice("Continuity2", &kinds, cont("bl_continuity2"))
        .num("Bulge1", e.number("bl_bulge", 1.0))
        .num("Bulge2", e.number("bl_bulge", 1.0));
    let to_c = |v: &str| match v {
        "Position" => Continuity::Position,
        "Tangency" => Continuity::Tangency,
        "G3" => Continuity::G3,
        "G4" => Continuity::G4,
        _ => Continuity::Curvature,
    };
    let (ea, eb) = (st.edges[0].clone(), st.edges[1].clone());
    let (fa, fb) = (faces_of(a).unwrap_or_default(), faces_of(b).unwrap_or_default());
    let tol = e.number("sw_tolerance", 0.001).max(1e-6);
    let frames = [(a, &ea, &fa), (b, &eb, &fb)].into_iter()
        .filter_map(|(s, edge, faces)| Some(edge.side(s, faces).ok()?.grip_frame(0.5)))
        .collect::<Vec<_>>();
    let interactive = e.flag("_surface_interactive", false) && frames.len() == 2;
    let arms = ["Bulge1", "Bulge2"];
    let span = if interactive { (dist(frames[0].0,frames[1].0)/3.).max(1e-9) } else { 1. };
    if interactive && let Some(i) = interaction::grip(e,2)
        && let Input::Point { point } | Input::Hover { point } = e.input {
        let (anchor,out,tan) = frames[i];
        let delta = sub(point,anchor);
        let mut c: Collected = serde_json::from_value(st.flow.clone()).unwrap_or_default();
        if e.flag("_surface_click", false) {
            c.pending = Some(arms[i].into());
        } else if e.flag("_curve_alt", false) {
            let along = dot(delta,tan);
            let normal = dot(delta,out);
            let d = dot(out,tan);
            st.skew[i] = ((along-d*normal)/(normal-d*along).max(1e-8)).clamp(-10.,10.);
            if e.flag("_curve_shift", false) { st.skew[1-i] = st.skew[i]; }
        } else {
            let bulge = (norm(delta)/span).clamp(0.01,100.).to_string();
            c.options.insert(arms[i].into(),bulge.clone());
            if e.flag("_curve_shift",false) { c.options.insert(arms[1-i].into(),bulge); }
        }
        st.flow = json!(c);
    }
    let make = |c: &Collected| -> Result<Geo, String> {
        let (one, two) = (ea.side(a, &fa)?, eb.side(b, &fb)?);
        Ok(blendsrf::blend_sides(
            &one,
            to_c(c.opt(&flow, "Continuity1")),
            c.num(&flow, "Bulge1").max(0.01),
            &two,
            to_c(c.opt(&flow, "Continuity2")),
            c.num(&flow, "Bulge2").max(0.01),
            tol, st.skew,
        )?
        .geo())
    };
    let mut sub = e.clone();
    sub.state = st.flow.clone();
    if entering || matches!(sub.input, Input::Selection | Input::Point { .. }) {
        sub.input = Input::Hover { point: [0.0; 3] };
    }
    let failed = std::cell::RefCell::new(None);
    let mut r = flow.step(
        &sub,
        &|c, _| match make(c) {
            Ok(g) => Show { geo: vec![g], ..Default::default() },
            Err(why) => {
                *failed.borrow_mut() = Some(why);
                Show::default()
            }
        },
        &|c| {
            let g = make(c)?;
            Ok(Reply::finish(vec![g]).say(format!("{label}: {} / {}, within {} mm", c.opt(&flow, "Continuity1"), c.opt(&flow, "Continuity2"), fmt(tol))))
        },
    );
    if !r.done {
        st.flow = r.state.clone();
        r.state = save(&st);
        if interactive && r.want == Want::Nothing {
            let c: Collected = serde_json::from_value(st.flow.clone()).unwrap_or_default();
            for (i, &(anchor,out,tan)) in frames.iter().enumerate() {
                let dir = unit(add(out,scale(tan,st.skew[i])));
                interaction::pair(&mut r,anchor,add(anchor,scale(dir,span*c.num(&flow,arms[i]))));
            }
            r.state["_handles"] = json!([r.state["_handles"][1],r.state["_handles"][3]]);
            r.want = Want::Point;
        }
        let why = failed.borrow_mut().take();
        if let (None, Some(why)) = (&r.error, why) {
            r = r.refuse(format!("{label}: {why}"));
        }
    }
    r
}

fn blend(e: &Event) -> Reply {
    let var = e.command == VAR_BLEND;
    let b0 = e.number("bl_bulge", 1.0);
    let b1 = if var {
        e.number("bl_end_bulge", 1.0)
    } else {
        b0
    };
    let label = if var {
        "Variable Blend Surface"
    } else {
        "Blend Surface"
    };
    built(
        e,
        label,
        "select two surfaces (their nearest edges are blended), Enter",
        || {
            let ss = nurbs_surfaces(e);
            if ss.len() != 2 {
                return Err("select two NURBS surfaces".into());
            }
            let (a, b) = (&ss[0].1, &ss[1].1);
            let cb = b.at_st(0.5, 0.5);
            let ca = a.at_st(0.5, 0.5);
            let (da, ta) = nearest_edge(a, cb);
            let (db, tb) = nearest_edge(b, ca);
            let n = 24;
            let (pa, na) = edge_rows(a, da, ta, n);
            let (mut pb, mut nb) = edge_rows(b, db, tb, n);
            if dist(pa[0], pb[0]) > dist(pa[0], pb[n - 1]) {
                pb.reverse();
                nb.reverse();
            }
            // Four rows of a cubic in the blend direction: edge, handle, handle, edge.
            let mut rows = vec![Vec::new(), Vec::new(), Vec::new(), Vec::new()];
            for k in 0..n {
                let t = k as f64 / (n - 1) as f64;
                let bulge = b0 + (b1 - b0) * t;
                let h = dist(pa[k], pb[k]) / 3.0 * bulge;
                rows[0].push(pa[k]);
                rows[1].push(add(pa[k], scale(na[k], h)));
                rows[2].push(add(pb[k], scale(nb[k], h)));
                rows[3].push(pb[k]);
            }
            Ok((
                vec![surface_on_grid(&rows, [3, 3]).ok_or("blend")?],
                "tangent blend between the edges".into(),
            ))
        },
    )
}

/// The nearest point of a mesh and its normal (as the mesh is wound).
fn mesh_point(m: &SelectedMesh, p: Vec3) -> Option<(Vec3, Vec3)> {
    let mut best: Option<(f64, Vec3, Vec3)> = None;
    for t in &m.triangles {
        let [a, b, c] = [
            m.vertices[t[0] as usize],
            m.vertices[t[1] as usize],
            m.vertices[t[2] as usize],
        ];
        let q = om9_addon_geom::sdf::closest_on_triangle(p, a, b, c);
        let d = dist(p, q);
        let n = cross(sub(b, a), sub(c, a));
        if norm(n) > 1e-18 && best.as_ref().is_none_or(|x| d < x.0) {
            best = Some((d, q, unit(n)));
        }
    }
    best.map(|b| (b.1, b.2))
}

/// Solve a 3×3 system `rows · x = rhs`.
fn solve3(r: [Vec3; 3], rhs: Vec3) -> Option<Vec3> {
    let det = dot(r[0], cross(r[1], r[2]));
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = [cross(r[1], r[2]), cross(r[2], r[0]), cross(r[0], r[1])];
    Some(scale(
        add(
            add(scale(inv[0], rhs[0]), scale(inv[1], rhs[1])),
            scale(inv[2], rhs[2]),
        ),
        1.0 / det,
    ))
}

/// Rows of a fillet (arcs) or chamfer (lines) along the intersection of two meshes, radius /
/// distance `r(t)` along it; `flip` picks the side of each surface.
/// FilletSrf / ChamferSrf command state.
#[derive(Serialize, Deserialize, Default, Clone)]
struct FilletState {
    /// First surface and where it was clicked (the side kept).
    first: Option<(String, Vec3)>,
    radius: Option<f64>,
    /// Chamfer distances on the first and second surface.
    distances: Option<[f64; 2]>,
    /// Asking for: 1 the radius or first distance, 2 the second distance.
    want: u8,
    trim: Option<bool>,
    extend: Option<bool>,
    split: Option<bool>,
}

/// A clicked face: the object, its place among the object's faces (none for a plain surface),
/// the surface under it and the spot clicked, which is the side kept.
struct Side {
    id: String,
    face: Option<usize>,
    surface: Geo,
    at: Vec3,
}

/// Faces of solids and trimmed surfaces for the fillet and chamfer commands.
fn faced(s: &Selected) -> bool {
    matches!(s.exact, Some(Geo::Brep { .. } | Geo::Trimmed { .. }))
}

fn side_of(e: &Event, id: &str, at: Vec3) -> Option<Side> {
    use om9_addon_geom::{edges, moveface};
    let geo = e.selection.iter().find(|s| s.id == id)?.exact.as_ref()?;
    let mut faces = edges::faces(geo)?;
    let (face, chosen) = match geo {
        Geo::Surface { .. } => (None, 0),
        Geo::Brep { .. } => { let i = moveface::face_at(geo, at)?; (Some(i), i) }
        _ => (Some(0), 0),
    };
    let Geo::Trimmed { surface, .. } = faces.swap_remove(chosen) else { return None };
    Some(Side { id: id.to_owned(), face, surface: *surface, at })
}

/// The face just clicked on, as the host names it.
fn clicked(e: &Event) -> Option<(String, Vec3)> {
    let id = e.text("_om9_picked", "");
    (matches!(e.input, Input::Selection) && !id.is_empty()).then_some(())?;
    e.selection.iter().find(|s| s.id == id && s.exact.is_some())?;
    Some((id.to_owned(), e.pick?))
}

/// The edges between two faces of one object.
fn between(e: &Event, a: &Side, b: &Side) -> Vec<Nc> {
    use om9_addon_geom::edges;
    let (Some(i), Some(j)) = (a.face, b.face) else { return Vec::new() };
    if a.id != b.id || i == j { return Vec::new(); }
    let faces = e.selection.iter().find(|s| s.id == a.id).and_then(|s| edges::faces(s.exact.as_ref()?)).unwrap_or_default();
    edges::edges(&faces).into_iter()
        .filter(|x| [i, j].iter().all(|f| x.uses.iter().any(|u| u[0] == *f)))
        .map(|x| x.curve).collect()
}

/// An edge of a solid with places along it (0..1) by length.
struct Way(Vec<(f64, Vec3)>);

impl Way {
    fn of(c: &Nc) -> Self {
        let (lo, hi) = om9_addon_geom::edges::domain(c);
        let n = if c.degree == 1 && c.points.len() == 2 { 1 } else { 256 };
        let mut run: Vec<(f64, Vec3)> = Vec::with_capacity(n + 1);
        for i in 0..=n {
            let p = c.eval(lo + (hi - lo) * i as f64 / n as f64);
            let s = run.last().map_or(0.0, |l| l.0 + dist(l.1, p));
            run.push((s, p));
        }
        let all = run.last().map_or(1.0, |l| l.0).max(1e-12);
        run.iter_mut().for_each(|r| r.0 /= all);
        Self(run)
    }

    fn at(&self, t: f64) -> Vec3 {
        let j = self.0.partition_point(|v| v.0 < t).clamp(1, self.0.len() - 1);
        let (a, b) = (self.0[j - 1], self.0[j]);
        add(a.1, scale(sub(b.1, a.1), ((t - a.0) / (b.0 - a.0).max(1e-12)).clamp(0.0, 1.0)))
    }

    fn place(&self, p: Vec3) -> f64 {
        self.0.windows(2).map(|w| {
            let d = sub(w[1].1, w[0].1);
            let k = (dot(sub(p, w[0].1), d) / dot(d, d).max(1e-300)).clamp(0.0, 1.0);
            (dist(p, add(w[0].1, scale(d, k))), w[0].0 + (w[1].0 - w[0].0) * k)
        }).min_by(|a, b| a.0.total_cmp(&b.0)).map_or(0.0, |x| x.1)
    }

    fn round(&self, sizes: &[(f64, f64, f64)], flat: bool, first: Vec3) -> EdgeRound {
        EdgeRound {
            along: [0.1, 0.35, 0.5, 0.75, 0.9].map(|t| self.at(t)).to_vec(),
            sizes: sizes.iter().map(|z| (self.at(z.0), z.1, z.2)).collect(),
            flat,
            first: flat.then_some(first),
        }
    }
}

/// Whether a point is inside a closed mesh: the solid angle the mesh fills around it.
fn in_solid(m: &SelectedMesh, p: Vec3) -> bool {
    let all: f64 = m.triangles.iter().map(|t| {
        let [a, b, c] = t.map(|i| sub(m.vertices[i as usize], p));
        let (la, lb, lc) = (norm(a), norm(b), norm(c));
        2.0 * dot(a, cross(b, c)).atan2(la * lb * lc + dot(a, b) * lc + dot(b, c) * la + dot(c, a) * lb)
    }).sum();
    all.abs() > 2.0 * std::f64::consts::PI
}

/// Whether two clicked faces are two.
fn two_faces(a: &Side, b: &Side) -> Result<(), String> {
    if a.id == b.id && a.face == b.face {
        return Err("that is the same face; click the face beside it".into());
    }
    Ok(())
}

/// The body to take off a solid for a chamfer whose distances change along the straight edge
/// between two flat faces: a wedge from the slanted face outwards.
fn chamfer_wedge(e: &Event, a: &Side, b: &Side, way: &Way, sizes: &[(f64, f64, f64)]) -> Result<Geo, String> {
    let simple = || "different distances along an edge need a straight edge between two flat faces; use the same distances (SetAll)".to_owned();
    let normal = |g: &Geo| {
        let s = Srf::of(g)?;
        let n = s.normal_st(0.5, 0.5);
        [(0.1, 0.1), (0.9, 0.1), (0.1, 0.9), (0.9, 0.9)].iter().all(|q| norm(cross(s.normal_st(q.0, q.1), n)) < 1e-6).then_some(unit(n))
    };
    let (n1, n2) = (normal(&a.surface).ok_or_else(simple)?, normal(&b.surface).ok_or_else(simple)?);
    let (start, end) = (way.at(0.0), way.at(1.0));
    let run = unit(sub(end, start));
    if way.0.iter().any(|(t, p)| dist(*p, add(start, scale(sub(end, start), *t))) > 1e-4) { return Err(simple()); }
    // Into each face, across the edge.
    let into = |n: Vec3, face: Vec3| {
        let d = unit(cross(n, run));
        if dot(d, sub(face, start)) < 0.0 { scale(d, -1.0) } else { d }
    };
    let (d1, d2) = (into(n1, a.at), into(n2, b.at));
    let mesh = e.selection.iter().find(|s| s.id == a.id).and_then(|s| s.mesh.as_ref()).ok_or_else(simple)?;
    let near = 0.02 * dist(start, end).min(1.0);
    let middle = add(way.at(0.5), scale(add(d1, d2), near));
    if !in_solid(mesh, middle) {
        return Err("only an outer edge can be cut off with changing distances".into());
    }
    let largest = sizes.iter().map(|z| z.1.max(z.2)).fold(0.0, f64::max);
    // Past an end that is in the open the wedge runs on, so a slanted end is cut whole too.
    let past = |p: Vec3, out: f64| {
        let probe = add(add(p, scale(run, out * near)), scale(add(d1, d2), near));
        if in_solid(mesh, probe) { 0.0 } else { 3.0 * largest }
    };
    let (before, after) = (past(start, -1.0), past(end, 1.0));
    let length = dist(start, end);
    let one: Vec<(f64, f64)> = sizes.iter().map(|z| (z.0, z.1)).collect();
    let two: Vec<(f64, f64)> = sizes.iter().map(|z| (z.0, z.2)).collect();
    let straight = sizes.len() == 2;
    let slopes = if straight { [(sizes[1].1 - sizes[0].1) / length, (sizes[1].2 - sizes[0].2) / length] } else { [0.0; 2] };
    let reach = |d: f64| if d.is_finite() { d } else { 0.0 };
    let section = |x: f64| {
        let t = (x / length).clamp(0.0, 1.0);
        let over = x - t * length;
        let r1 = reach(om9_addon_geom::fillet::profile(&one, t, false) + over * slopes[0]).max(1e-3);
        let r2 = reach(om9_addon_geom::fillet::profile(&two, t, false) + over * slopes[1]).max(1e-3);
        let p = add(start, scale(run, x));
        let (q1, q2) = (add(p, scale(d1, r1)), add(p, scale(d2, r2)));
        let slant = unit(sub(q1, q2));
        let margin = 0.5 * largest;
        vec![add(q1, scale(slant, margin)), add(q2, scale(slant, -margin)), sub(p, scale(unit(add(d1, d2)), 3.0 * largest))]
    };
    let mut places: Vec<f64> = if straight { vec![0.0, length] } else { (0..=32).map(|i| length * f64::from(i) / 32.0).collect() };
    if straight {
        places = vec![-before, length + after];
    } else {
        if before > 0.0 { places.insert(0, -before); }
        if after > 0.0 { places.push(length + after); }
    }
    let sections: Vec<Vec<Vec3>> = places.into_iter().map(section).collect();
    om9_addon_geom::solids::rail_loft(&sections, false).ok_or_else(simple)
}

/// Rhino 5 FilletSrf (Radius) and ChamferSrf (Distances): Select first surface, Select second
/// surface; each click says the side kept, so which corner is rounded or cut.
fn fillet_srf(e: &Event) -> Reply {
    let chamfer = e.command == CHAMFER;
    let (label, noun) = if chamfer { ("Chamfer Surfaces", "chamfer") } else { ("Fillet Surfaces", "fillet") };
    let mut st: FilletState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    if matches!(e.input, Input::Start) {
        st = FilletState::default();
    }
    let radius = st.radius.unwrap_or_else(|| e.number("fs_radius", 1.0));
    let dist0 = e.number("cs_distance", 1.0);
    let dists = st.distances.unwrap_or([dist0, e.number("cs_second_distance", dist0)]);
    let save = |st: &FilletState| serde_json::to_value(st).unwrap_or(Value::Null);
    let surfaces: Vec<&Selected> = e.selection.iter().filter(|s| matches!(s.exact, Some(Geo::Surface { .. }))).collect();
    // Meshes (no exact surface): the mesh fillet / chamfer, both picked, Enter.
    if surfaces.is_empty() && !e.selection.iter().any(faced) && !meshes(e).is_empty() && st.first.is_none() {
        return fillet(e);
    }
    // A preselected surface's kept side: its middle, or a point beside it when the middle lies
    // on the other surface (where they cross, neither side would be picked).
    let center = |s: &Selected| {
        let Some(f) = Srf::of(s.exact.as_ref().unwrap()) else { return s.bbox[0] };
        let others: Vec<Srf> = surfaces.iter().filter(|o| o.id != s.id).filter_map(|o| Srf::of(o.exact.as_ref()?)).collect();
        let clear = |p: Vec3| others.iter().all(|o| {
            let (u, v) = o.closest_st(p);
            dist(o.at_st(u, v), p) > 1e-3
        });
        [(0.5, 0.5), (0.3, 0.5), (0.7, 0.5), (0.5, 0.3), (0.5, 0.7), (0.2, 0.2), (0.8, 0.8)]
            .iter()
            .map(|&(a, b)| f.at_st(a, b))
            .find(|p| clear(*p))
            .unwrap_or_else(|| f.at_st(0.5, 0.5))
    };
    let number = |t: &str| t.trim().replace(',', ".").parse::<f64>().ok().filter(|v| *v > 0.0);
    let mut error = None;
    match &e.input {
        Input::Option { name, value } if name.eq_ignore_ascii_case("Radius") && !chamfer => match value.as_deref().and_then(number) {
            Some(r) => st.radius = Some(r),
            None => st.want = 1,
        },
        Input::Option { name, value } if name.eq_ignore_ascii_case("Distances") && chamfer => {
            // `Distances=1,2` (or one number for both) at once; without a value one after the other.
            let both: Option<Vec<f64>> = value.as_deref().map(|v| v.split([',', ' ']).filter(|t| !t.is_empty()).map(number).collect()).unwrap_or(None);
            match both.as_deref() {
                Some([a, b]) => st.distances = Some([*a, *b]),
                Some([a]) => st.distances = Some([*a, *a]),
                _ => st.want = 1,
            }
        }
        Input::Option { name, value } if ["Trim", "Extend", "Split"].iter().any(|n| name.eq_ignore_ascii_case(n)) => {
            let (slot, key, default) = if name.eq_ignore_ascii_case("Trim") {
                (&mut st.trim, "fs_trim", true)
            } else if name.eq_ignore_ascii_case("Extend") {
                (&mut st.extend, "fs_extend", true)
            } else {
                (&mut st.split, "fs_split", false)
            };
            let now = slot.unwrap_or_else(|| e.flag(key, default));
            *slot = Some(match value.as_deref() {
                Some(v) => v.eq_ignore_ascii_case("yes"),
                None => !now,
            });
        }
        Input::Text { text } if st.want > 0 => match number(text) {
            Some(v) if chamfer => {
                let mut d = dists;
                d[usize::from(st.want - 1)] = v;
                st.distances = Some(d);
                st.want = if st.want == 1 { 2 } else { 0 };
            }
            Some(v) => {
                st.radius = Some(v);
                st.want = 0;
            }
            None => error = Some(format!("{text}: type a number more than 0")),
        },
        Input::Enter if st.want > 0 => st.want = if chamfer && st.want == 1 { 2 } else { 0 },
        _ => {}
    }
    let dists = st.distances.unwrap_or(dists);
    if st.want > 0 {
        let prompt = match (chamfer, st.want) {
            (false, _) => format!("Radius <{}>", fmt(radius)),
            (true, 1) => format!("First chamfer distance <{}>", fmt(dists[0])),
            (true, _) => format!("Second chamfer distance <{}>", fmt(dists[1])),
        };
        let r = Reply::ask(prompt, save(&st)).want(Want::Number);
        return match error {
            Some(why) => r.refuse(why),
            None => r,
        };
    }
    let trim = st.trim.unwrap_or_else(|| e.flag("fs_trim", true));
    let extend = st.extend.unwrap_or_else(|| e.flag("fs_extend", true));
    let split = st.split.unwrap_or_else(|| e.flag("fs_split", false));
    let options = || {
        let mut v = if chamfer {
            let mut t = OptionToken::action("Distances");
            t.value = Some(format!("{},{}", fmt(dists[0]), fmt(dists[1])));
            vec![t]
        } else {
            vec![OptionToken::number("Radius", Some(radius))]
        };
        v.push(OptionToken::toggle("Extend", extend));
        v.push(OptionToken::toggle("Trim", trim));
        v.push(OptionToken::toggle("Split", split));
        v
    };
    // The picks: preselected surfaces count in order (their middles as the kept sides).
    let pick_of = |s: &Selected| e.pick.unwrap_or_else(|| center(s));
    let ask = |st: &FilletState, error: Option<String>| {
        let prompt = format!("Select {} surface to {noun}", if st.first.is_none() { "first" } else { "second" });
        let mut r = Reply::ask(prompt, save(st)).want(Want::Objects).with_options(options());
        r.pick = vec!["face".into()];
        match error { Some(why) => r.refuse(why), None => r }
    };
    // Faces of solids and trimmed surfaces: each click says which one.
    let is_faced = |id: &str| e.selection.iter().any(|s| s.id == id && faced(s));
    if let Some((id, at)) = clicked(e) {
        match st.first.clone() {
            None => {
                st.first = Some((id, at));
                return ask(&st, error);
            }
            Some((first, at1)) if is_faced(&first) || is_faced(&id) => {
                let sides = side_of(e, &first, at1).zip(side_of(e, &id, at)).ok_or_else(|| "select two surfaces".to_owned());
                let done = sides.and_then(|(a, b)| {
                    two_faces(&a, &b)?;
                    let shared = between(e, &a, &b);
                    let what = if chamfer { format!("distances {}, {} mm", fmt(dists[0]), fmt(dists[1])) } else { format!("radius {} mm", fmt(radius)) };
                    if trim && !shared.is_empty() {
                        let sizes = if chamfer { (0.0, dists[0], dists[1]) } else { (0.0, radius, radius) };
                        let mut r = Reply::finish(Vec::new()).say(format!("{label}: {what}"));
                        r.edits.push(SolidEdit {
                            id: a.id.clone(),
                            edges: shared.iter().map(|c| Way::of(c).round(&[sizes], chamfer, a.at)).collect(),
                            ..Default::default()
                        });
                        return Ok(r);
                    }
                    let tol = e.number("sw_tolerance", 0.001).max(1e-6);
                    let f = if chamfer {
                        om9_addon_geom::fillet::chamfer_with(&a.surface, &b.surface, dists[0], dists[1], a.at, b.at, tol, extend)?.0
                    } else {
                        om9_addon_geom::fillet::fillet_with(&a.surface, &b.surface, radius, a.at, b.at, tol, extend)?.0
                    };
                    let r = Reply::finish(vec![f.geo()]).say(format!("{label}: {what}"));
                    Ok(if trim || split { r.say(format!("{label}: not trimmed: the faces do not share an edge")) } else { r })
                });
                return done.unwrap_or_else(|why| ask(&st, Some(format!("{label}: {why}"))));
            }
            Some(_) => {}
        }
    }
    if st.first.as_ref().is_some_and(|(id, _)| is_faced(id)) {
        return ask(&st, error);
    }
    if st.first.is_none() {
        if let Some(s) = surfaces.first() {
            let at = if matches!(e.input, Input::Start) { center(s) } else { pick_of(s) };
            st.first = Some((s.id.clone(), at));
        }
    }
    let second = st.first.as_ref().and_then(|(id, _)| surfaces.iter().find(|s| &s.id != id).copied());
    let (Some((first_id, keep1)), Some(second)) = (st.first.clone(), second) else {
        return ask(&st, error);
    };
    let keep2 = if matches!(e.input, Input::Start) { center(second) } else { pick_of(second) };
    let Some(first) = surfaces.iter().find(|s| s.id == first_id) else {
        return ask(&FilletState::default(), None);
    };
    let tol = e.number("sw_tolerance", 0.001).max(1e-6);
    let (g1, g2) = (first.exact.as_ref().unwrap(), second.exact.as_ref().unwrap());
    let made = if chamfer {
        om9_addon_geom::fillet::chamfer_with(g1, g2, dists[0], dists[1], keep1, keep2, tol, extend)
            .map(|(f, on)| (f, on, format!("distances {}, {} mm", fmt(dists[0]), fmt(dists[1]))))
    } else {
        om9_addon_geom::fillet::fillet_with(g1, g2, radius, keep1, keep2, tol, extend)
            .map(|(f, on)| (f, on, format!("radius {} mm, within {} mm", fmt(radius), fmt(tol))))
    };
    match made {
        Ok((f, on, what)) => {
            let mut r = Reply::finish(vec![f.geo()]).say(format!("{label}: {what}"));
            if trim || split {
                // Trim=Yes: each input trimmed along its edge of the new surface, the side
                // picked kept. Split=Yes (Trim=No): each input cut there into two surfaces.
                // With Extend, only the part of the edge lying on that input cuts it.
                let edge = |k: usize| -> Option<Nc> {
                    let whole = Nc {
                        degree: f.degree[0],
                        points: f.rows.iter().map(|row| if k == 0 { row[0] } else { row[row.len() - 1] }).collect(),
                        knots: f.knots[0].clone(),
                    };
                    let [a, b] = on[k];
                    if b - a < 1e-9 {
                        None
                    } else if a <= 1e-12 && b >= 1.0 - 1e-12 {
                        Some(whole)
                    } else {
                        whole.part(a, b)
                    }
                };
                let mut done = Vec::new();
                let mut extra = Vec::new();
                for (sel, g, k, keep) in [(*first, g1, 0, keep1), (second, g2, 1, keep2)] {
                    let Some(curve) = edge(k) else {
                        r = r.say(format!("{label}: not trimmed: the edge is not on a surface"));
                        continue;
                    };
                    // Rhino keeps the part beyond the fillet's edge, away from where the
                    // surfaces cross: from the fillet's middle (projected on this input)
                    // through its edge, whatever spot of that side was picked.
                    let keep = (|| {
                        let srf = Srf::of(g)?;
                        let row = f.rows.get(f.rows.len() / 2)?;
                        // A chamfer has only its two edges: the middle between them.
                        let point = |h: &[f64; 4]| [h[0] / h[3], h[1] / h[3], h[2] / h[3]];
                        let mid = if row.len() == 2 { scale(add(point(&row[0]), point(&row[1])), 0.5) } else { point(row.get(row.len() / 2)?) };
                        let (u, v) = srf.closest_st(mid);
                        let foot = srf.at_st(u, v);
                        let at = curve.eval(0.5);
                        let away = sub(at, foot);
                        (norm(away) > 1e-9).then(|| add(at, away))
                    })()
                    .unwrap_or(keep);
                    if trim {
                        match om9_addon_geom::trimsides::trim_keeping(g, &curve, keep) {
                            Ok(t) => done.push(Replacement { id: sel.id.clone(), geo: t }),
                            Err(why) => r = r.say(format!("{label}: not trimmed: {why}")),
                        }
                    } else {
                        match om9_addon_geom::trimsides::split_keeping(g, &curve, keep) {
                            Ok([a, b]) => {
                                done.push(Replacement { id: sel.id.clone(), geo: a });
                                extra.push(b);
                            }
                            Err(why) => r = r.say(format!("{label}: not split: {why}")),
                        }
                    }
                }
                if done.len() == 2 {
                    r.replace = done;
                    r.create.extend(extra);
                }
            }
            r
        }
        Err(why) => {
            // Keep the first pick; ask for the second again.
            let mut again = st.clone();
            again.first = Some((first_id, keep1));
            ask(&again, Some(format!("{label}: {why}")))
        }
    }
}

pub fn fillet_rows(
    a: &SelectedMesh,
    b: &SelectedMesh,
    r: &dyn Fn(f64) -> f64,
    flip: [bool; 2],
    chamfer: bool,
    n: usize,
) -> Option<Vec<Vec<Vec3>>> {
    let mut chains = section::mesh_intersection(a, b);
    chains.sort_by(|x, y| y.0.len().cmp(&x.0.len()));
    let (pts, closed) = chains.into_iter().next()?;
    let curve = resample(&pts, closed, n);
    let path = Path::new(&curve, closed)?;
    let count = curve.len();
    let mut rows = Vec::new();
    for (k, c) in curve.iter().enumerate() {
        let s = path.closest(*c);
        let tan = path.tangent(s);
        let (_, mut n1) = mesh_point(a, *c)?;
        let (_, mut n2) = mesh_point(b, *c)?;
        if flip[0] {
            n1 = scale(n1, -1.0);
        }
        if flip[1] {
            n2 = scale(n2, -1.0);
        }
        let rr = r(k as f64 / (count - 1).max(1) as f64);
        // The ball touches both surfaces on their back sides: dot(o − c, n) = −r.
        let o = add(*c, solve3([n1, n2, tan], [-rr, -rr, 0.0])?);
        let t1 = add(o, scale(n1, rr));
        let t2 = add(o, scale(n2, rr));
        let row: Vec<Vec3> = if chamfer {
            (0..9)
                .map(|i| add(t1, scale(sub(t2, t1), i as f64 / 8.0)))
                .collect()
        } else {
            let (x, y) = (unit(sub(t1, o)), sub(t2, o));
            let yy = unit(sub(y, scale(x, dot(y, x))));
            let ang = dot(unit(y), x).clamp(-1.0, 1.0).acos();
            (0..9)
                .map(|i| {
                    let a = ang * i as f64 / 8.0;
                    add(o, scale(add(scale(x, a.cos()), scale(yy, a.sin())), rr))
                })
                .collect()
        };
        rows.push(row);
    }
    if closed {
        rows.push(rows[0].clone());
    }
    Some(rows)
}

fn fillet(e: &Event) -> Reply {
    let cmd = e.command.as_str();
    let chamfer = matches!(cmd, CHAMFER | VAR_CHAMFER);
    let var = matches!(cmd, VAR_FILLET | VAR_CHAMFER);
    let label = match cmd {
        FILLET => "Fillet Surfaces",
        VAR_FILLET => "Variable Fillet",
        CHAMFER => "Chamfer Surfaces",
        _ => "Variable Chamfer",
    };
    let r0 = e.number("fs_radius", 1.0);
    let r1 = if var {
        e.number("fs_end_radius", e.number("fs_radius", 1.0))
    } else {
        r0
    };
    let flip = [
        e.flag("fs_flip_first", false),
        e.flag("fs_flip_second", false),
    ];
    built(e, label, "select two intersecting surfaces, Enter", || {
        let ms = meshes(e);
        if ms.len() != 2 {
            return Err("select two surfaces that cross".into());
        }
        let rows = fillet_rows(
            ms[0].mesh.as_ref().unwrap(),
            ms[1].mesh.as_ref().unwrap(),
            &|t| r0 + (r1 - r0) * t,
            flip,
            chamfer,
            48,
        )
        .ok_or("the surfaces do not cross")?;
        Ok((
            vec![surface(&rows)?],
            format!(
                "{} {}{}",
                if chamfer { "distance" } else { "radius" },
                fmt(r0),
                if var {
                    format!(" → {}", fmt(r1))
                } else {
                    String::new()
                }
            ),
        ))
    })
}

// ---- offsets, tween, merge, match ------------------------------------------------------------

/// Rhino 5 OffsetSrf: Select surfaces to offset, Enter, Offset distance <d> (FlipAll Loose
/// Tolerance BothSides DeleteInput). Planes, spheres and open cylinders offset exactly;
/// free-form surfaces within the tolerance; meshes vertex by vertex.
fn offset_srf(e: &Event) -> Reply {
    let interactive = e.flag("_surface_interactive",false);
    let mut input=e.clone();
    let mut flips: std::collections::BTreeSet<String>=serde_json::from_value(e.state["flips"].clone()).unwrap_or_default();
    let prior: Collected=serde_json::from_value(e.state.clone()).unwrap_or_default();
    if interactive && prior.selected && prior.pending.is_none() && let Input::Point{point}=e.input {
        let hit=nurbs_surfaces(e).into_iter().map(|(s,f)|{
            let (u,v)=f.closest_st(point);
            (dist(point,f.at_st(u,v)),s.id.clone())
        }).min_by(|a,b|a.0.total_cmp(&b.0));
        if let Some((_,id))=hit {
            if !flips.remove(&id) {flips.insert(id);}
            input.input=Input::Hover{point};
        }
    }
    let flow = Flow::new("Offset Surface")
        .select_prompt("Select surfaces to offset")
        .number("Offset distance", e.number("os_distance", 1.0))
        .toggle("FlipAll", e.flag("os_flip", false))
        .toggle("Solid", false)
        .toggle("Loose", e.flag("os_loose", false))
        .num("Tolerance", e.number("os_tolerance", 0.0))
        .toggle("BothSides", e.flag("os_both_sides", false))
        .toggle("DeleteInput", false);
    let flow=if interactive {flow.num("Distance",e.number("os_distance",1.))} else {flow};
    if interactive && prior.selected && prior.pending.is_none() && matches!(input.input,Input::Enter) {
        input.input=Input::Text{text:prior.num(&flow,"Distance").to_string()};
    }
    let make = |c: &Collected| -> Result<(Vec<Geo>, Vec<String>, String), String> {
        let d = c.n(0).unwrap_or_else(|| if interactive {c.num(&flow,"Distance")} else {flow_default(&flow,"Offset distance",1.)});
        let d = if c.yes(&flow, "FlipAll") { -d } else { d };
        let tol = match c.num(&flow, "Tolerance") {
            t if t > 0.0 => t,
            _ => e.number("sw_tolerance", 0.001).max(1e-6),
        };
        let loose = c.yes(&flow, "Loose");
        let sides: Vec<f64> = if c.yes(&flow, "BothSides") { vec![d, -d] } else { vec![d] };
        let mut out = Vec::new();
        let mut used = Vec::new();
        let (mut exact_n, mut worst) = (0, 0.0f64);
        let solid = c.yes(&flow, "Solid");
        for s in e.selection.iter().filter(|s| matches!(s.exact, Some(Geo::Surface { .. }))) {
            let mut made = Vec::new();
            for dd in &sides {
                let o = om9_addon_geom::offset::offset(s.exact.as_ref().unwrap(), if flips.contains(&s.id) {-*dd} else {*dd}, tol, loose)?;
                exact_n += usize::from(o.exact);
                worst = worst.max(o.deviation);
                made.push(o.geo);
            }
            if solid {
                // Rhino Solid=Yes: the two sides (the input and its offset, or both offsets)
                // closed by ruled faces along the open edges, one solid.
                let pair = if made.len() == 2 { (made[0].clone(), made[1].clone()) } else { (s.exact.clone().unwrap(), made[0].clone()) };
                let solid = offset_solid(&pair.0, &pair.1).ok_or("Offset Surface: could not close the offset into a solid")?;
                exact_n += 1;
                out.push(solid);
            } else {
                out.extend(made);
            }
            used.push(s.id.clone());
        }
        // Trimmed surfaces and polysurfaces (Rhino offsets them keeping their trims): each
        // face's surface is offset, its trim loops carried onto the offset surface.
        let rest: Vec<&Selected> = e.selection.iter().filter(|s| !used.contains(&s.id)).collect();
        for s in rest {
            let faces: Vec<&Geo> = match &s.exact {
                Some(g @ Geo::Trimmed { .. }) => vec![g],
                Some(Geo::Brep { faces, .. }) => faces.iter().collect(),
                _ => continue,
            };
            if solid {
                return Err("Offset Surface: Solid=Yes needs untrimmed surfaces".into());
            }
            for dd in &sides {
                let mut made = Vec::new();
                for f in &faces {
                    let (base, loops) = match f {
                        Geo::Trimmed { surface, loops, .. } => (&**surface, Some(loops)),
                        g @ Geo::Surface { .. } => (*g, None),
                        _ => continue,
                    };
                    let o = om9_addon_geom::offset::offset(base, *dd, tol, loose)?;
                    exact_n += usize::from(o.exact);
                    worst = worst.max(o.deviation);
                    made.push(match loops {
                        None => o.geo,
                        Some(loops) => {
                            let loops = loops
                                .iter()
                                .map(|l| l.iter().map(|c| carry_trim(c, base, &o.geo)).collect::<Option<Vec<Geo>>>())
                                .collect::<Option<Vec<Vec<Geo>>>>()
                                .ok_or("Offset Surface: could not carry the trims onto the offset")?;
                            Geo::Trimmed { surface: Box::new(o.geo), loops, display: None }
                        }
                    });
                }
                match made.len() {
                    0 => continue,
                    1 => out.push(made.pop().unwrap()),
                    _ => out.push(Geo::Brep { faces: made, solid: false, display: None }),
                }
            }
            used.push(s.id.clone());
        }
        // Meshes: every vertex along its averaged normal.
        let mesh_sel: Vec<&Selected> = meshes(e).into_iter().filter(|s| !used.contains(&s.id)).collect();
        for s in mesh_sel {
            let m = s.mesh.as_ref().unwrap();
            let mut vn = vec![[0.0; 3]; m.vertices.len()];
            for t in &m.triangles {
                let [a, b, cc] = t.map(|i| m.vertices[i as usize]);
                let n = cross(sub(b, a), sub(cc, a));
                for &i in t {
                    vn[i as usize] = add(vn[i as usize], n);
                }
            }
            for dd in &sides {
                let moved = Mesh {
                    vertices: m.vertices.iter().zip(&vn).map(|(p, n)| add(*p, scale(unit(*n), *dd))).collect(),
                    triangles: m.triangles.clone(),
                };
                out.push(moved.geo("Offset", None, None));
            }
            used.push(s.id.clone());
        }
        if out.is_empty() {
            return Err("select surfaces or meshes".into());
        }
        let how = if exact_n == out.len() { "exact".to_owned() } else { format!("within {} mm", fmt(worst.max(1e-6).min(tol))) };
        let what = format!("{} offsets {} mm, {how}", sides.len() * used.len(), fmt(d.abs()));
        Ok((out, used, what))
    };
    let mut r=flow.step(
        &input,
        &|c, _| Show { geo: make(c).map(|m| m.0).unwrap_or_default(), ..Default::default() },
        &|c| {
            let (out, used, what) = make(c)?;
            let mut r = Reply::finish(out).say(format!("Offset Surface: {what}"));
            if c.yes(&flow, "DeleteInput") {
                r.delete = used;
            }
            Ok(r)
        },
    );
    if interactive && !r.done {
        let c:Collected=serde_json::from_value(r.state.clone()).unwrap_or_default();
        r.state["flips"]=json!(flips);
        if c.selected && c.pending.is_none() {
            r.prompt=format!("Click surface to flip or enter offset distance <{}>",fmt(c.num(&flow,"Distance")));
            for (obj,f) in nurbs_surfaces(e) {
                let p=f.at_st(0.5,0.5);
                let d=c.num(&flow,"Distance");
                let d=if c.yes(&flow,"FlipAll") ^ flips.contains(&obj.id) {-d} else {d};
                let arm=scale(f.normal_st(0.5,0.5),d);
                let tip=add(p,arm);
                let side=unit(sub(f.at_st(0.51,0.5),p));
                r.preview.push(Geo::Line{start:p,end:tip});
                for sign in [-1.,1.] {
                    r.preview.push(Geo::Line{start:tip,end:add(sub(tip,scale(arm,0.25)),scale(side,sign*d*0.12))});
                }
            }
        }
    }
    r
}

/// Trim curve `c` on surface `base`, carried onto `moved` (its offset, same parameters): each
/// point goes to the offset surface's point at the same (s, t). A plain move (a plane's offset)
/// keeps the curve exact; otherwise the carried samples are interpolated.
fn carry_trim(c: &Geo, base: &Geo, moved: &Geo) -> Option<Geo> {
    let nc = Nc::from_geo(c)?;
    let (fa, fb) = (Srf::of(base)?, Srf::of(moved)?);
    let n = (nc.points.len() * 4).max(24);
    let mut st = fa.closest_st(nc.eval(0.0));
    let mut shifts = Vec::with_capacity(n + 1);
    let mut pts = Vec::with_capacity(n + 1);
    for k in 0..=n {
        let p = nc.eval(k as f64 / n as f64);
        st = if k == 0 { st } else { fa.closest_st_near(p, st.0, st.1) };
        let q = fb.at_st(st.0, st.1);
        shifts.push(sub(q, fa.at_st(st.0, st.1)));
        pts.push(q);
    }
    let first = shifts[0];
    if shifts.iter().all(|v| dist(*v, first) < 1e-9) {
        let mut moved = nc.clone();
        for p in &mut moved.points {
            for i in 0..3 {
                p[i] += first[i] * p[3];
            }
        }
        return Some(moved.to_geo());
    }
    om9_addon_geom::interp::interpolate(
        &pts,
        3.min(pts.len() - 1),
        om9_addon_geom::interp::Knots::Chord,
        None,
        None,
        om9_addon_geom::interp::Closing::Open,
    )
}

/// Two surfaces with the same parameter box (a surface and its offset) closed into one solid:
/// a ruled face between each pair of matching open edges. A closed direction (a ring band)
/// has no side there; an edge shrunk to a point (a pole) has none either.
fn offset_solid(a: &Geo, b: &Geo) -> Option<Geo> {
    let (fa, fb) = (Srf::of(a)?, Srf::of(b)?);
    let mut faces = vec![a.clone(), b.clone()];
    for dir in 0..2 {
        if om9_addon_geom::fit::closed_in(&fa, dir, 1e-6) {
            continue;
        }
        for at in [0.0, 1.0] {
            let (ea, eb) = (fa.isocurve(dir, at), fb.isocurve(dir, at));
            let mut pair = [Nc::from_geo(&ea)?, Nc::from_geo(&eb)?];
            let len = |c: &Nc| (0..8).map(|k| dist(c.eval(k as f64 / 8.0), c.eval((k + 1) as f64 / 8.0))).sum::<f64>();
            if len(&pair[0]) < 1e-9 && len(&pair[1]) < 1e-9 {
                continue;
            }
            exact::make_compatible(&mut pair);
            let [x, y] = pair;
            faces.push(exact::surface(&[x.points.clone(), y.points.clone()], [1, x.degree], [vec![0.0, 0.0, 1.0, 1.0], x.knots.clone()]));
        }
    }
    Some(Geo::Brep { faces, solid: true, display: None })
}

fn offset(e: &Event) -> Reply {
    let var = e.command == VAR_OFFSET;
    let d = e.number("os_distance", 1.0);
    let corners = [
        d,
        e.number("os_d10", d),
        e.number("os_d01", d),
        e.number("os_d11", d),
    ];
    let flip = e.flag("os_flip", false);
    let label = if var {
        "Variable Offset Surface"
    } else {
        "Offset Surface"
    };
    built(e, label, "select surfaces, Enter", || {
        let mut out = Vec::new();
        for (_, s) in nurbs_surfaces(e) {
            let (nu, nv) = (24, 24);
            let rows: Vec<Vec<Vec3>> = (0..nu)
                .map(|i| {
                    let a = i as f64 / (nu - 1) as f64;
                    (0..nv)
                        .map(|j| {
                            let b = j as f64 / (nv - 1) as f64;
                            let dd = if var {
                                corners[0] * (1.0 - a) * (1.0 - b)
                                    + corners[1] * a * (1.0 - b)
                                    + corners[2] * (1.0 - a) * b
                                    + corners[3] * a * b
                            } else {
                                d
                            };
                            let n = s.normal_st(a, b);
                            add(s.at_st(a, b), scale(n, if flip { -dd } else { dd }))
                        })
                        .collect()
                })
                .collect();
            out.push(surface(&rows)?);
        }
        // Meshes: every vertex along its averaged normal.
        let exact: Vec<&str> = nurbs_surfaces(e)
            .iter()
            .map(|(s, _)| s.id.as_str())
            .collect();
        for s in meshes(e)
            .into_iter()
            .filter(|s| !exact.contains(&s.id.as_str()))
        {
            let m = s.mesh.as_ref().unwrap();
            let mut vn = vec![[0.0; 3]; m.vertices.len()];
            for t in &m.triangles {
                let [a, b, c] = [
                    m.vertices[t[0] as usize],
                    m.vertices[t[1] as usize],
                    m.vertices[t[2] as usize],
                ];
                let n = cross(sub(b, a), sub(c, a));
                for &i in t {
                    vn[i as usize] = add(vn[i as usize], n);
                }
            }
            let v: Vec<Vec3> = m
                .vertices
                .iter()
                .zip(&vn)
                .map(|(p, n)| add(*p, scale(unit(*n), if flip { -d } else { d })))
                .collect();
            out.push(Geo::Mesh {
                name: format!("{} offset", s.name),
                vertices: v,
                triangles: m.triangles.clone(),
                meta: None,
                layer: None,
            });
        }
        if out.is_empty() {
            return Err("select surfaces or meshes".into());
        }
        let k = out.len();
        Ok((out, format!("{k} offsets {} mm", fmt(d))))
    })
}

fn tween(e: &Event) -> Reply {
    let count = e.number("tw_count", 1.0).round().clamp(1.0, 50.0) as usize;
    built(e, "Tween Surfaces", "select two surfaces, Enter", || {
        let ss = nurbs_surfaces(e);
        if ss.len() != 2 {
            return Err("select two NURBS surfaces".into());
        }
        // Rhino 5 MatchMethod=None made exact: corners matched, the surfaces made compatible,
        // corresponding control points connected.
        let out = om9_addon_geom::surfedit::tween(ss[0].0.exact.as_ref().unwrap(), ss[1].0.exact.as_ref().unwrap(), count)?;
        Ok((out, format!("{count} surfaces between (exact)")))
    })
}

/// MergeSrf command state: the options typed on the command line.
#[derive(Serialize, Deserialize, Default, Clone)]
struct MergeState {
    smooth: Option<bool>,
    tolerance: Option<f64>,
    roundness: Option<f64>,
    /// Waiting for a number: "Tolerance" or "RoundnessFactor".
    want: Option<String>,
}

/// Rhino 5 MergeSrf: Select a pair of surfaces to merge (Smooth Tolerance RoundnessFactor);
/// the second pick merges. Smooth=No is exact.
fn merge(e: &Event) -> Reply {
    let label = "Merge Surfaces";
    let mut st: MergeState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    if matches!(e.input, Input::Start) {
        st = MergeState::default();
    }
    let save = |st: &MergeState| serde_json::to_value(st).unwrap_or(Value::Null);
    let mut error = None;
    match &e.input {
        Input::Option { name, value } => {
            let parsed = value.as_deref().and_then(|v| v.trim().replace(',', ".").parse::<f64>().ok());
            if name.eq_ignore_ascii_case("Smooth") {
                let now = st.smooth.unwrap_or_else(|| e.flag("ms_smooth", true));
                st.smooth = Some(match value.as_deref() {
                    Some(v) => v.eq_ignore_ascii_case("yes"),
                    None => !now,
                });
            } else if name.eq_ignore_ascii_case("Tolerance") || name.eq_ignore_ascii_case("RoundnessFactor") {
                match parsed {
                    Some(v) if name.eq_ignore_ascii_case("Tolerance") => st.tolerance = Some(v),
                    Some(v) => st.roundness = Some(v),
                    None => st.want = Some(name.clone()),
                }
            }
        }
        Input::Text { text } if st.want.is_some() => match text.trim().replace(',', ".").parse::<f64>() {
            Ok(v) => {
                if st.want.as_deref().is_some_and(|w| w.eq_ignore_ascii_case("Tolerance")) {
                    st.tolerance = Some(v);
                } else {
                    st.roundness = Some(v);
                }
                st.want = None;
            }
            Err(_) => error = Some(format!("{text}: type a number")),
        },
        Input::Enter if st.want.is_some() => st.want = None,
        _ => {}
    }
    let smooth = st.smooth.unwrap_or_else(|| e.flag("ms_smooth", true));
    let tol = st.tolerance.unwrap_or_else(|| e.number("ms_tolerance", 0.001));
    let roundness = st.roundness.unwrap_or_else(|| e.number("ms_roundness", 1.0));
    if let Some(w) = &st.want {
        let now = if w.eq_ignore_ascii_case("Tolerance") { tol } else { roundness };
        let r = Reply::ask(format!("{w} <{}>", fmt(now)), save(&st)).want(Want::Number);
        return match error {
            Some(why) => r.refuse(why),
            None => r,
        };
    }
    let options = vec![
        OptionToken::toggle("Smooth", smooth),
        OptionToken::number("Tolerance", Some(tol)),
        OptionToken::number("RoundnessFactor", Some(roundness)),
    ];
    let surfaces: Vec<&Selected> = e.selection.iter().filter(|s| matches!(s.exact, Some(Geo::Surface { .. }))).collect();
    let ask = |st: &MergeState| Reply::ask("Select a pair of surfaces to merge", save(st)).want(Want::Objects).with_options(options.clone());
    if surfaces.len() < 2 {
        let r = ask(&st);
        return match error {
            Some(why) => r.refuse(why),
            None => r,
        };
    }
    if tol <= 0.0 {
        return ask(&st).refuse(format!("{label}: the tolerance must be more than 0"));
    }
    let (a, b) = (surfaces[0], surfaces[1]);
    match om9_addon_geom::merge::merge(a.exact.as_ref().unwrap(), b.exact.as_ref().unwrap(), smooth, roundness, tol) {
        Ok(g) => {
            let mut r = Reply::finish(Vec::new()).say(format!("{label}: {}", if smooth { "smooth" } else { "exact" }));
            r.replace.push(Replacement { id: a.id.clone(), geo: g });
            r.delete = vec![b.id.clone()];
            r
        }
        Err(why) => ask(&st).refuse(format!("{label}: {why}")),
    }
}

/// Rhino 5 MatchSrf: Select untrimmed surface edge to change, Select target surface edge
/// (a click near each), then Continuity (Position / Tangency / Curvature) with a preview;
/// Enter changes the first surface.
fn match_srf(e: &Event) -> Reply {
    use om9_addon_geom::matchsrf::{self, Continuity, Edge};
    let label = "Match Surface";
    let mut st: BlendState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    if matches!(e.input, Input::Start) {
        st = BlendState::default();
    }
    let save = |st: &BlendState| serde_json::to_value(st).unwrap_or(Value::Null);
    if let Input::Option { name, value } = &e.input && name.eq_ignore_ascii_case("AutoChain") && st.edges.len() < 2 {
        st.chain = value.as_ref().map_or(!st.chain, |v| v.eq_ignore_ascii_case("yes"));
    }
    let chain = OptionToken::toggle("AutoChain", st.chain);
    let entering = match pick_two_edges(e, &mut st.edges, ["Select untrimmed surface edge to change", "Select target surface edge"], st.chain, true) {
        Ok(entering) => entering,
        Err((prompt, want)) => return Reply::ask(prompt, save(&st)).want(want).with_options(vec![chain]),
    };
    let find = |id: &str| e.selection.iter().find(|s| s.id == id);
    let (Some(a), Some(b)) = (find(&st.edges[0].id), find(&st.edges[1].id)) else {
        return Reply::ask("Select untrimmed surface edge to change", save(&BlendState::default())).want(Want::Objects);
    };
    let flow = Flow::new(label)
        .no_selection()
        .plain()
        .confirm("Press Enter to match, or change an option")
        .choice(
            "Continuity",
            &["Position", "Tangency", "Curvature"],
            match e.text("sm_continuity", "tangency") {
                "position" => "Position",
                "curvature" => "Curvature",
                _ => "Tangency",
            },
        )
        .toggle("Average", e.flag("sm_average", false));
    let (ea, eb) = (st.edges[0].clone(), st.edges[1].clone());
    let fb = faces_of(b).unwrap_or_default();
    let tol = e.number("sw_tolerance", 0.001).max(1e-6);
    // The changed surface, and with Average=Yes the changed target too.
    let make = |c: &Collected| -> Result<(Geo, Option<Geo>), String> {
        let cont = match c.opt(&flow, "Continuity") {
            "Position" => Continuity::Position,
            "Curvature" => Continuity::Curvature,
            _ => Continuity::Tangency,
        };
        let ga = a.exact.as_ref().unwrap();
        let edge = |x: &PickedEdge| x.whole.map(|(dir, at_end)| Edge { dir, at_end });
        let e1 = edge(&ea).ok_or("the surface to change must be untrimmed")?;
        if c.yes(&flow, "Average") {
            let e2 = edge(&eb).ok_or("Average needs two untrimmed surfaces")?;
            matchsrf::match_average(ga, e1, b.exact.as_ref().unwrap(), e2, cont, tol).map(|(x, y)| (x, Some(y)))
        } else {
            matchsrf::match_side(ga, e1, &eb.side(b, &fb)?, cont, tol).map(|x| (x, None))
        }
    };
    let mut sub = e.clone();
    sub.state = st.flow.clone();
    if entering || matches!(sub.input, Input::Selection | Input::Point { .. }) {
        sub.input = Input::Hover { point: [0.0; 3] };
    }
    let failed = std::cell::RefCell::new(None);
    let mut r = flow.step(
        &sub,
        &|c, _| match make(c) {
            Ok((g, other)) => Show { geo: std::iter::once(g).chain(other).collect(), ..Default::default() },
            Err(why) => {
                *failed.borrow_mut() = Some(why);
                Show::default()
            }
        },
        &|c| {
            let (g, other) = make(c)?;
            let avg = if other.is_some() { ", average" } else { "" };
            let mut r = Reply::finish(Vec::new()).say(format!("{label}: {}{avg}", c.opt(&flow, "Continuity")));
            r.replace.push(Replacement { id: a.id.clone(), geo: g });
            if let Some(o) = other {
                r.replace.push(Replacement { id: b.id.clone(), geo: o });
            }
            Ok(r)
        },
    );
    if !r.done {
        st.flow = r.state.clone();
        r.state = save(&st);
        let why = failed.borrow_mut().take();
        if let (None, Some(why)) = (&r.error, why) {
            r = r.refuse(format!("{label}: {why}"));
        }
    }
    r
}

fn drape(e: &Event) -> Reply {
    let density = e.number("dr_density", 30.0).round().clamp(4.0, 200.0) as usize;
    let flow = Flow::new("Drape")
        .point("First corner of the drape area")
        .point("Opposite corner");
    let make = |c: &Collected, end: Option<Vec3>| -> Result<Geo, String> {
        let (Some(a), Some(b)) = (c.p(0), c.p(1).or(end)) else {
            return Err("pick the area".into());
        };
        let n = e.plane.normal();
        let targets: Vec<Target> = meshes(e)
            .iter()
            .filter_map(|s| Target::new(s.mesh.as_ref().unwrap(), n))
            .collect();
        if targets.is_empty() {
            return Err("select the objects to drape over".into());
        }
        let (la, lb) = (e.plane.local(a), e.plane.local(b));
        let floor = targets.iter().flat_map(|_| [0.0]).fold(0.0, f64::min);
        let rows: Vec<Vec<Vec3>> = (0..density)
            .map(|i| {
                let u = la[0] + (lb[0] - la[0]) * i as f64 / (density - 1) as f64;
                (0..density)
                    .map(|j| {
                        let v = la[1] + (lb[1] - la[1]) * j as f64 / (density - 1) as f64;
                        let p = e.plane.at(u, v, 1e6);
                        targets
                            .iter()
                            .filter_map(|t| t.drop(p))
                            .map(|h| h.0)
                            .max_by(|x, y| dot(*x, n).total_cmp(&dot(*y, n)))
                            .unwrap_or_else(|| e.plane.at(u, v, floor))
                    })
                    .collect()
            })
            .collect();
        surface_on_grid(&rows, [3, 3]).ok_or_else(|| "drape".to_owned())
    };
    flow.step(
        e,
        &|c, h| Show {
            geo: make(c, h).into_iter().collect(),
            ..Default::default()
        },
        &|c| Ok(Reply::finish(vec![make(c, None)?]).say("Drape: done")),
    )
}

fn heightfield(e: &Event) -> Reply {
    let file = e.text("hf_file", "").to_owned();
    let width = e.number("hf_width", 20.0);
    let height = e.number("hf_height", 1.0);
    let density = e.number("hf_density", 60.0).round().clamp(4.0, 300.0) as usize;
    let invert = e.flag("hf_invert", false);
    let flow = Flow::new("Heightfield from Image")
        .no_selection()
        .point("Lower left corner");
    let flow = if e.flag("_surface_interactive", false) {
        flow.value("Opposite corner or length", width)
    } else { flow };
    flow.step(e, &|_, _| Show::default(), &|c| {
        if file.trim().is_empty() {
            return Err("choose the image file in the builder (File=…)".into());
        }
        let img = om9_tools::read_image(std::path::Path::new(&file))?;
        let l = e.plane.local(c.p(0).unwrap());
        let aspect = img.h as f64 / img.w.max(1) as f64;
        let (width, depth) = if let Some(p) = c.p(1) {
            let q = e.plane.local(p);
            let (x, y) = (q[0]-l[0], q[1]-l[1]);
            (x, if e.flag("_curve_shift", false) { (x.abs()*aspect).copysign(y) } else { y })
        } else {
            let w = c.n(0).unwrap_or(width);
            (w, w * aspect)
        };
        if width.abs() < 1e-9 || depth.abs() < 1e-9 { return Err("choose a non-empty rectangle".into()); }
        let (nu, nv) = (density, (density as f64 * aspect).round().clamp(2.,300.) as usize);
        let rows: Vec<Vec<Vec3>> = (0..nu)
            .map(|i| {
                let x = i as f64 / (nu - 1) as f64;
                (0..nv)
                    .map(|j| {
                        let y = j as f64 / (nv - 1) as f64;
                        let (px, py) = (
                            (x * (img.w - 1) as f64).round() as usize,
                            ((1.0 - y) * (img.h - 1) as f64).round() as usize,
                        );
                        let g = img.px[py * img.w + px];
                        let z = if invert { 1.0 - g } else { g } * height;
                        e.plane
                            .at(l[0] + x * width, l[1] + y * depth, l[2] + z)
                    })
                    .collect()
            })
            .collect();
        Ok(
            Reply::finish(vec![surface_on_grid(&rows, [3, 3]).ok_or("heightfield")?]).say(format!(
                "Heightfield: {} × {} mm, {} mm high",
                fmt(width),
                fmt(depth),
                fmt(height)
            )),
        )
    })
}

// ---- edits of one surface --------------------------------------------------------------------

/// The NURBS surface of a selected surface or one-face trimmed surface, with its trim loops
/// (none for an untrimmed surface).
fn rebuild_input(s: &Selected) -> Option<(&Geo, &[Vec<Geo>])> {
    match s.exact.as_ref()? {
        g @ Geo::Surface { .. } => Some((g, &[])),
        Geo::Trimmed { surface, loops, .. } if matches!(**surface, Geo::Surface { .. }) => Some((surface, loops)),
        _ => None,
    }
}

/// Trim loops moved from surface `a` onto its rebuild `b` by parameter (Rhino's Retrim keeps
/// the 2D trim curves): each loop point's (s, t) on `a`, then that point on `b`.
fn retrimmed(a: &Srf, b: &Srf, loops: &[Vec<Geo>]) -> Vec<Vec<Geo>> {
    loops
        .iter()
        .map(|lp| {
            let mut pts: Vec<Vec3> = Vec::new();
            for c in lp {
                let mut q = nurbs::samples(c, 200);
                if pts.last().zip(q.first()).is_some_and(|(x, y)| dist(*x, *y) < 1e-9) {
                    q.remove(0);
                }
                pts.extend(q);
            }
            if pts.len() > 2 && dist(pts[0], *pts.last().unwrap()) < 1e-9 {
                pts.pop();
            }
            let mut st = a.closest_st(pts[0]);
            let points = pts
                .iter()
                .map(|p| {
                    st = a.closest_st_near(*p, st.0, st.1);
                    b.at_st(st.0, st.1)
                })
                .collect();
            vec![Geo::Polyline { points, closed: true }]
        })
        .collect()
}

/// Rhino 5 / Matrix Rebuild (surfaces): Select surfaces to rebuild, Enter, then the Rebuild
/// Surface Options (point count U and V with the current ones in brackets, degree U and V,
/// Delete input, Current layer, Retrim, the maximum deviation, the preview), OK. Unjoined
/// surfaces only (trimmed ones keep their trims with Retrim); the result is a least-squares
/// fit on uniform knots, its open edges' corners kept and a closed direction kept smooth.
fn rebuild(e: &Event) -> Reply {
    let flow = Flow::new("Rebuild Surface")
        .select_prompt("Select surfaces to rebuild")
        .confirm("Rebuild Surface. Press Enter when done")
        .num("PointCountU", e.number("sr_u_points", 10.0))
        .num("PointCountV", e.number("sr_v_points", 10.0))
        .num("DegreeU", e.number("sr_degree", 3.0))
        .num("DegreeV", e.number("sr_degree_v", 3.0))
        .toggle("DeleteInput", true)
        .toggle("CurrentLayer", false)
        .toggle("Retrim", true);
    let inputs: Vec<(&Selected, &Geo, &[Vec<Geo>])> =
        e.selection.iter().filter_map(|s| rebuild_input(s).map(|(g, l)| (s, g, l))).collect();
    let joined = e.selection.iter().filter(|s| matches!(s.exact, Some(Geo::Brep { .. }))).count();
    let make = |c: &Collected| -> Result<(Vec<(String, Geo)>, f64), String> {
        let n = [c.num(&flow, "PointCountU").round(), c.num(&flow, "PointCountV").round()];
        let d = [c.num(&flow, "DegreeU").round(), c.num(&flow, "DegreeV").round()];
        if d.iter().any(|v| !(1.0..=11.0).contains(v)) {
            return Err("Degree is a whole number from 1 to 11".into());
        }
        if n.iter().any(|v| !(2.0..=1000.0).contains(v)) {
            return Err("Point count is a whole number from 2 to 1000".into());
        }
        let (n, d) = ([n[0] as usize, n[1] as usize], [d[0] as usize, d[1] as usize]);
        if n[0] < d[0] + 1 || n[1] < d[1] + 1 {
            return Err(format!("Point count must be at least Degree + 1 ({} × {})", d[0] + 1, d[1] + 1));
        }
        if inputs.is_empty() {
            return Err(if joined > 0 {
                "Rebuild works on unjoined surfaces: Explode the polysurface first".into()
            } else {
                "select surfaces".into()
            });
        }
        let mut worst = 0.0f64;
        let mut out = Vec::new();
        for (s, g, loops) in &inputs {
            let f = Srf::of(g).ok_or("Rebuild failed")?;
            let r = om9_addon_geom::fit::rebuild_surface(&f, n, d).ok_or("Rebuild failed")?;
            let rs = Srf::of(&r).ok_or("Rebuild failed")?;
            worst = worst.max(surface_gap(&f, &rs, (2 * n[0].max(n[1])).clamp(12, 60)));
            let geo = if c.yes(&flow, "Retrim") && !loops.is_empty() {
                Geo::Trimmed { loops: retrimmed(&f, &rs, loops), surface: Box::new(r), display: None }
            } else {
                r
            };
            out.push((s.id.clone(), geo));
        }
        Ok((out, worst))
    };
    let worst_seen = std::cell::Cell::new(None::<f64>);
    let mut r = flow.step(
        e,
        &|c, _| {
            let m = make(c);
            worst_seen.set(m.as_ref().ok().map(|m| m.1));
            Show { geo: m.map(|m| m.0.into_iter().map(|x| x.1).collect()).unwrap_or_default(), ..Default::default() }
        },
        &|c| {
            let (made, worst) = make(c)?;
            let note = format!("Rebuild Surface: {} surfaces, maximum deviation {} mm", made.len(), fmt(worst));
            let delete = c.yes(&flow, "DeleteInput");
            if delete && !c.yes(&flow, "CurrentLayer") {
                let mut r = Reply::finish(Vec::new()).say(note);
                r.replace = made.into_iter().map(|(id, geo)| Replacement { id, geo }).collect();
                return Ok(r);
            }
            // A new object (on the current layer); with DeleteInput the input goes.
            let mut r = Reply::finish(made.iter().map(|m| m.1.clone()).collect()).say(note);
            if delete {
                r.delete = made.into_iter().map(|m| m.0).collect();
            }
            Ok(r)
        },
    );
    if !r.done && matches!(r.want, Want::Nothing) {
        // Rhino's dialog: the current point counts and degrees in brackets, the maximum
        // deviation under the options.
        let now: Vec<([usize; 2], [usize; 2])> = inputs
            .iter()
            .filter_map(|(_, g, _)| match g {
                Geo::Surface { size, degree, .. } => Some((*size, *degree)),
                _ => None,
            })
            .collect();
        let range = |v: Vec<usize>| -> String {
            let (lo, hi) = (v.iter().copied().min().unwrap_or(0), v.iter().copied().max().unwrap_or(0));
            if lo == hi { format!("({lo})") } else { format!("({lo}…{hi})") }
        };
        if !now.is_empty() {
            r.notes.push(("PointCountU".into(), range(now.iter().map(|x| x.0[0]).collect())));
            r.notes.push(("PointCountV".into(), range(now.iter().map(|x| x.0[1]).collect())));
            r.notes.push(("DegreeU".into(), range(now.iter().map(|x| x.1[0]).collect())));
            r.notes.push(("DegreeV".into(), range(now.iter().map(|x| x.1[1]).collect())));
        }
        if let Some(w) = worst_seen.get() {
            r.notes.push((String::new(), format!("Maximum deviation: {} mm", fmt(w))));
        }
        for g in ["Point count|PointCountU,PointCountV", "Degree|DegreeU,DegreeV", "Options|DeleteInput,CurrentLayer,Retrim"] {
            r.notes.push(("@group".into(), g.into()));
        }
        let current = match now.as_slice() {
            [(n, d)] => format!("now ({} × {}) points, degree ({} × {})", n[0], n[1], d[0], d[1]),
            many => format!("{} surfaces", many.len()),
        };
        let dev = worst_seen.get().map_or(String::new(), |w| format!(". Maximum deviation: {} mm", fmt(w)));
        r.prompt = format!("Rebuild Surface: {current}{dev}. Press Enter when done");
    }
    r
}

/// Largest distance from a surface `b` to a surface `a` it was fitted to, over a k × k grid
/// of `b`: each sample projected on `a` (Gauss-Newton from the same parameters, since a fit
/// keeps the parameters close; the two may differ in parameterisation, so the distance is to
/// the surface, not to the point of the same parameters).
fn surface_gap(a: &Srf, b: &Srf, k: usize) -> f64 {
    let mut m: f64 = 0.0;
    let h = 1e-6;
    for i in 0..=k {
        for j in 0..=k {
            let (s0, t0) = (i as f64 / k as f64, j as f64 / k as f64);
            let p = b.at_st(s0, t0);
            let (mut s, mut t) = (s0, t0);
            let mut d = dist(a.at_st(s, t), p);
            for _ in 0..8 {
                let q = a.at_st(s, t);
                let r = sub(p, q);
                let ds = {
                    let s2 = if s + h <= 1.0 { s + h } else { s - h };
                    scale(sub(a.at_st(s2, t), q), 1.0 / (s2 - s))
                };
                let dt = {
                    let t2 = if t + h <= 1.0 { t + h } else { t - h };
                    scale(sub(a.at_st(s, t2), q), 1.0 / (t2 - t))
                };
                let (aa, ab, bb) = (dot(ds, ds), dot(ds, dt), dot(dt, dt));
                let det = aa * bb - ab * ab;
                if det.abs() < 1e-300 {
                    break;
                }
                let (ra, rb) = (dot(r, ds), dot(r, dt));
                let (s2, t2) = (
                    (s + (bb * ra - ab * rb) / det).clamp(0.0, 1.0),
                    (t + (aa * rb - ab * ra) / det).clamp(0.0, 1.0),
                );
                let d2 = dist(a.at_st(s2, t2), p);
                if d2 >= d {
                    break;
                }
                (s, t, d) = (s2, t2, d2);
            }
            m = m.max(d);
        }
    }
    m
}

/// Rhino 5 FitSrf: Select surfaces, then the fitting tolerance (options UDegree, VDegree,
/// DeleteInput). The fewest control points (interpolating a uniform grid, the count growing
/// by about half each try) whose surface stays within the tolerance of the input, checked
/// between the fitted points where the error peaks.
fn refit(e: &Event) -> Reply {
    // Rhino 5 FitSrf: Select surfaces to fit, Enter, Fitting tolerance (DeleteInput, UDegree,
    // VDegree), Enter.
    let flow = Flow::new("Refit to Tolerance")
        .select_prompt("Select surfaces to fit")
        .number("Fitting tolerance", e.number("srf_tolerance", 0.01))
        .toggle("DeleteInput", e.flag("rf_delete_input", true))
        .num("UDegree", e.number("rf_degree_u", 3.0))
        .num("VDegree", e.number("rf_degree_v", 3.0));
    let make = |c: &Collected| -> Result<(Vec<(String, Geo)>, Vec<Geo>, String), String> {
        let tol = c.n(0).unwrap_or(flow_default(&flow, "Fitting tolerance", 0.01)).max(1e-6);
        let deg = [
            (c.num(&flow, "UDegree").round() as usize).clamp(1, 7),
            (c.num(&flow, "VDegree").round() as usize).clamp(1, 7),
        ];
        let delete_input = c.yes(&flow, "DeleteInput");

            let mut items = Vec::new();
            let mut extra = Vec::new();
            let mut worst: f64 = 0.0;
            for (s, f) in nurbs_surfaces(e) {
                let mut n = deg[0].max(deg[1]) + 1;
                let mut best = None;
                loop {
                    if let Some(g) = surface_through(&grid(&f, n, n), deg) {
                        let d = Srf::of(&g).map_or(f64::MAX, |x| surface_gap(&f, &x, (2 * (n - 1)).clamp(16, 160)));
                        let ok = d <= tol;
                        best = Some((g, d));
                        if ok || n >= 160 {
                            break;
                        }
                    }
                    if n >= 160 {
                        break;
                    }
                    n = (n + n / 2).clamp(n + 1, 160);
                }
                if let Some((g, d)) = best {
                    worst = worst.max(d);
                    if delete_input {
                        items.push((s.id.clone(), g));
                    } else {
                        extra.push(g);
                    }
                }
            }
            let k = items.len() + extra.len();
            let what = if worst <= tol {
                format!("{k} surfaces within {} mm (maximum deviation {} mm)", fmt(tol), fmt(worst))
            } else {
                format!("{k} surfaces, maximum deviation {} mm (more than {} mm)", fmt(worst), fmt(tol))
            };
            Ok((items, extra, what))
            };
    flow.step(
        e,
        &|c, _| Show {
            geo: make(c).map(|(a, b, _)| a.into_iter().map(|x| x.1).chain(b).collect()).unwrap_or_default(),
            ..Default::default()
        },
        &|c| {
            let (items, extra, what) = make(c)?;
            if items.is_empty() && extra.is_empty() {
                return Err("Refit to Tolerance: select NURBS surfaces".into());
            }
            let mut r = Reply::finish(extra).say(format!("Refit to Tolerance: {what}"));
            r.replace = items.into_iter().map(|(id, geo)| Replacement { id, geo }).collect();
            Ok(r)
        },
    )
}

fn shrink(e: &Event) -> Reply {
    replaced(
        e,
        "Shrink Trimmed Surface",
        "select trimmed surfaces, Enter",
        || {
            let mut items = Vec::new();
            for (s, f) in nurbs_surfaces(e) {
                let Some(m) = &s.mesh else { continue };
                // The trimmed part (its tessellation) covers this parameter box.
                let (mut lo, mut hi) = ([1.0f64; 2], [0.0f64; 2]);
                for v in m.vertices.iter().step_by((m.vertices.len() / 400).max(1)) {
                    let (a, b) = f.closest_st(*v);
                    lo = [lo[0].min(a), lo[1].min(b)];
                    hi = [hi[0].max(a), hi[1].max(b)];
                }
                if hi[0] - lo[0] > 0.999 && hi[1] - lo[1] > 0.999 {
                    continue;
                }
                // Rhino: full-multiplicity knots at the box, the outer control points dropped
                // (a small margin kept, as ShrinkTrimmedSrf does); the surface is unchanged.
                let m = 0.01;
                let (u, v) = ([(lo[0] - m).max(0.0), (hi[0] + m).min(1.0)], [(lo[1] - m).max(0.0), (hi[1] + m).min(1.0)]);
                if let Ok(g) = om9_addon_geom::surfedit::shrink(s.exact.as_ref().unwrap(), u, v) {
                    items.push((s.id.clone(), g));
                }
            }
            let k = items.len();
            if k == 0 {
                return Err("the surfaces already fit their trims".into());
            }
            Ok((items, Vec::new(), format!("{k} surfaces shrunk")))
        },
    )
}

/// Rhino 5 Untrim (all trims of the selected surfaces; `brep_data`: trimmed surfaces and
/// one-face B-Reps arrive exactly). KeepTrimObjects=Yes also leaves the trim curves.
fn untrim(e: &Event) -> Reply {
    let keep = e.state.get("keep").and_then(Value::as_bool).unwrap_or(false);
    let keep = match &e.input {
        Input::Option { name, .. } if name == "KeepTrimObjects" => !keep,
        _ => keep,
    };
    let mut r = replaced(e, "Untrim", "select trimmed surfaces, Enter", || {
        let mut items = Vec::new();
        let mut kept = Vec::new();
        for s in &e.selection {
            match &s.exact {
                Some(Geo::Trimmed { surface, loops, .. }) => {
                    items.push((s.id.clone(), (**surface).clone()));
                    if keep {
                        kept.extend(loops.iter().flatten().cloned());
                    }
                }
                // A surface with no trims stays as it is (Rhino: nothing to untrim).
                Some(g @ Geo::Surface { .. }) => items.push((s.id.clone(), g.clone())),
                _ => {}
            }
        }
        let k = items.len();
        Ok((items, kept, format!("{k} surfaces back to their full domain")))
    });
    if !r.done {
        r.state = json!({ "keep": keep });
        r = r.with_options(vec![OptionToken::toggle("KeepTrimObjects", keep)]);
    }
    r
}

/// Rhino 5 Split (Isocurve): Select surface to split, Select isocurve location (Direction
/// U / V / Both, the isocurve follows the pointer); exact pieces (knot insertion).
fn split(e: &Event) -> Reply {
    let flow = Flow::new("Split at Isocurve")
        .select_prompt("Select surface to split")
        .point("Select isocurve location")
        .choice("Direction", &["U", "V", "Both"], "U");
    let target = || nurbs_surfaces(e).into_iter().next();
    let iso = |c: &Collected, at: Vec3| -> Vec<Geo> {
        let Some((_, f)) = target() else { return vec![] };
        let (a, b) = f.closest_st(at);
        match c.opt(&flow, "Direction") {
            "U" => vec![f.isocurve(0, a)],
            "V" => vec![f.isocurve(1, b)],
            _ => vec![f.isocurve(0, a), f.isocurve(1, b)],
        }
    };
    flow.step(
        e,
        &|c, h| Show { geo: h.map(|p| iso(c, p)).unwrap_or_default(), ..Default::default() },
        &|c| {
            let p = c.p(0).ok_or("pick the isocurve location")?;
            let (sel, f) = target().ok_or("select a NURBS surface")?;
            let g = sel.exact.as_ref().unwrap();
            let (a, b) = f.closest_st(p);
            let split = om9_addon_geom::surfedit::split_at;
            let pieces: Vec<Geo> = match c.opt(&flow, "Direction") {
                "U" => {
                    let (x, y) = split(g, 0, a)?;
                    vec![x, y]
                }
                "V" => {
                    let (x, y) = split(g, 1, b)?;
                    vec![x, y]
                }
                _ => {
                    let (x, y) = split(g, 0, a)?;
                    let (x1, x2) = split(&x, 1, b)?;
                    let (y1, y2) = split(&y, 1, b)?;
                    vec![x1, x2, y1, y2]
                }
            };
            let n = pieces.len();
            let mut it = pieces.into_iter();
            let first = it.next().unwrap();
            let mut r = Reply::finish(it.collect()).say(format!("Split at Isocurve: {n} surfaces (exact)"));
            r.replace.push(Replacement { id: sel.id.clone(), geo: first });
            Ok(r)
        },
    )
}

/// ExtendSrf command state.
#[derive(Serialize, Deserialize, Default, Clone)]
struct ExtendState {
    /// The surface and its edge (direction, at the far end).
    edge: Option<(String, usize, bool)>,
    smooth: Option<bool>,
}

/// Rhino 5 ExtendSrf: Select edge of surface to extend (Type=Smooth/Line), Extension factor
/// <d> (typed, Enter for the default), with a preview. Smooth is exact (the same surface,
/// longer); Line continues straight along the edge's tangents.
fn extend(e: &Event) -> Reply {
    let label = "Extend Surface";
    let mut st: ExtendState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    if matches!(e.input, Input::Start) {
        st = ExtendState::default();
    }
    let save = |st: &ExtendState| serde_json::to_value(st).unwrap_or(Value::Null);
    let smooth = st.smooth.unwrap_or_else(|| e.text("es_type", "smooth") != "line");
    let length = e.number("es_length", 1.0);
    if let Input::Option { name, value } = &e.input {
        if name.eq_ignore_ascii_case("Type") {
            let now = match value.as_deref() {
                Some(v) => !v.eq_ignore_ascii_case("line"),
                None => !smooth,
            };
            st.smooth = Some(now);
        }
    }
    let smooth = st.smooth.unwrap_or(smooth);
    let type_token = || OptionToken::choice("Type", if smooth { "Smooth" } else { "Line" }, &["Smooth", "Line"]);
    let surfaces: Vec<&Selected> = e.selection.iter().filter(|s| matches!(s.exact, Some(Geo::Surface { .. }))).collect();
    // The edge: the one nearest the click (on the surface clicked, or the one preselected).
    if st.edge.is_none() {
        let at = match &e.input {
            Input::Point { point } => Some(*point),
            Input::Selection => e.pick,
            _ => None,
        };
        if let (Some(p), Some(s)) = (at, surfaces.last()) {
            if let Some(f) = Srf::of(s.exact.as_ref().unwrap()) {
                let (dir, at) = nearest_edge(&f, p);
                st.edge = Some((s.id.clone(), dir, at > 0.5));
            }
        }
        if st.edge.is_none() {
            // A surface already picked: click near its edge.
            let want = if surfaces.is_empty() { Want::Objects } else { Want::Point };
            return Reply::ask("Select edge of surface to extend", save(&st)).want(want).with_options(vec![type_token()]);
        }
    }
    let (id, dir, at_end) = st.edge.clone().unwrap();
    let Some(sel) = surfaces.iter().find(|s| s.id == id) else {
        return Reply::ask("Select edge of surface to extend", save(&ExtendState::default())).want(Want::Objects);
    };
    let g = sel.exact.as_ref().unwrap();
    let run = |len: f64| om9_addon_geom::extend::extend(g, dir, at_end, len, smooth);
    let typed = match &e.input {
        Input::Text { text } => Some(text.trim().replace(',', ".").parse::<f64>().map_err(|_| format!("{text}: type a number"))),
        Input::Enter => Some(Ok(length)),
        _ => None,
    };
    let ask = |st: &ExtendState| {
        let mut r = Reply::ask(format!("Extension factor <{}>", fmt(length)), save(st))
            .want(Want::Number)
            .with_options(vec![type_token()]);
        if let Ok(g) = run(length) {
            r = r.preview(vec![g]);
        }
        r
    };
    match typed {
        Some(Ok(len)) => match run(len) {
            Ok(out) => {
                let mut r = Reply::finish(Vec::new()).say(format!("{label}: {} mm, {}", fmt(len), if smooth { "smooth (exact)" } else { "line" }));
                r.replace.push(Replacement { id: id.clone(), geo: out });
                r
            }
            Err(why) => ask(&st).refuse(format!("{label}: {why}")),
        },
        Some(Err(why)) => ask(&st).refuse(why),
        None => ask(&st),
    }
}

/// Fin command state.
#[derive(Serialize, Deserialize, Default, Clone)]
struct FinState {
    curve: Option<String>,
    surface: Option<String>,
    tangent: Option<bool>,
    /// Heights set so far: (place on the curve, height).
    #[serde(default)]
    heights: Vec<(f64, f64)>,
    /// A place picked, waiting for its height.
    #[serde(default)]
    at: Option<f64>,
}

/// Rhino 5 Fin: Select curve on surface, Select surface, Pick a location on the curve for a
/// height, the height (typed, or a point: its distance off the surface), then Pick location
/// to set another height, or press Enter if the surface should be uniform in height.
/// Direction Normal / Tangent. A height typed at the first prompt makes a uniform fin at once.
fn fin_cmd(e: &Event) -> Reply {
    let label = "Extrude Curve Normal to Surface";
    let mut st: FinState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    if matches!(e.input, Input::Start) {
        st = FinState::default();
    }
    let save = |st: &FinState| serde_json::to_value(st).unwrap_or(Value::Null);
    if let Input::Option { name, value } = &e.input {
        if name.eq_ignore_ascii_case("Direction") {
            let now = st.tangent.unwrap_or(false);
            st.tangent = Some(match value.as_deref() {
                Some(v) => v.eq_ignore_ascii_case("tangent"),
                None => !now,
            });
        }
    }
    let tangent = st.tangent.unwrap_or(false);
    let options = vec![OptionToken::choice("Direction", if tangent { "Tangent" } else { "Normal" }, &["Normal", "Tangent"])];
    let flip = e.flag("en_flip", false);
    let height0 = e.number("en_height", 1.0) * if flip { -1.0 } else { 1.0 };
    if st.curve.is_none() {
        st.curve = curves(e).first().map(|c| c.id.clone());
    }
    if st.surface.is_none() {
        st.surface = e.selection.iter().find(|s| matches!(s.exact, Some(Geo::Surface { .. }))).map(|s| s.id.clone());
    }
    let by_id = |id: &Option<String>| id.as_ref().and_then(|id| e.selection.iter().find(|s| &s.id == id));
    let (Some(curve), Some(srf)) = (by_id(&st.curve), by_id(&st.surface)) else {
        let prompt = if st.curve.is_none() { "Select curve on surface" } else { "Select surface" };
        return Reply::ask(prompt, save(&st)).want(Want::Objects).with_options(options);
    };
    let Some(c) = nc_of(curve) else {
        return Reply::ask("Select curve on surface", save(&FinState::default())).want(Want::Objects).refuse(format!("{label}: the curve has no curve data"));
    };
    let g = srf.exact.as_ref().unwrap();
    let tol = e.number("sw_tolerance", 0.001).max(1e-6);
    // A point gives the height: its distance off the surface at the nearest place on the
    // curve (signed by the normal).
    let height_of = |p: Vec3| -> Option<f64> {
        let f = Srf::of(g)?;
        let t = c.closest(p);
        let q = c.eval(t);
        let (a, b) = f.closest_st(q);
        let n = f.normal_st(a, b);
        Some(dot(sub(p, q), n))
    };
    let make = |hs: &[(f64, f64)]| om9_addon_geom::fillet::fin_heights(&c, g, hs, tangent, tol).map(|f| f.geo());
    let finish = |hs: &[(f64, f64)]| -> Reply {
        match make(hs) {
            Ok(out) => {
                let what = if hs.len() == 1 {
                    format!("height {} mm", fmt(hs[0].1))
                } else {
                    format!("{} heights, {} to {} mm", hs.len(), fmt(hs.iter().map(|x| x.1).fold(f64::MAX, f64::min)), fmt(hs.iter().map(|x| x.1).fold(f64::MIN, f64::max)))
                };
                Reply::finish(vec![out]).say(format!("{label}: {what}, within {} mm", fmt(tol)))
            }
            Err(why) => Reply::ask(format!("Height <{}>", fmt(height0)), save(&FinState { heights: Vec::new(), at: None, ..st.clone() }))
                .want(Want::Point)
                .with_options(options.clone())
                .refuse(format!("{label}: {why}")),
        }
    };
    let typed = |text: &str| text.trim().replace(',', ".").parse::<f64>();
    // Waiting for the height at a picked place.
    if let Some(at) = st.at {
        let height = match &e.input {
            Input::Text { text } => match typed(text) {
                Ok(v) => Some(v),
                Err(_) => return Reply::ask(format!("Height <{}>", fmt(height0)), save(&st)).want(Want::Point).with_options(options).refuse(format!("{text}: type a number")),
            },
            Input::Point { point } => height_of(*point),
            Input::Enter => Some(height0),
            _ => None,
        };
        if let Some(h) = height {
            if h.abs() < 1e-12 {
                return Reply::ask(format!("Height <{}>", fmt(height0)), save(&st)).want(Want::Point).with_options(options).refuse(format!("{label}: the height must not be 0"));
            }
            st.heights.retain(|x| (x.0 - at).abs() > 1e-9);
            st.heights.push((at, h));
            st.at = None;
            let mut r = Reply::ask("Pick location to set another height, or press Enter if the surface should be uniform in height", save(&st)).want(Want::Point).with_options(options);
            if let Ok(out) = make(&st.heights) {
                r = r.preview(vec![out]);
            }
            return r;
        }
        let mut r = Reply::ask(format!("Height <{}>", fmt(height0)), save(&st)).want(Want::Point).with_options(options);
        let mut hs = st.heights.clone();
        if let Some(h) = match &e.input {
            Input::Hover { point } => height_of(*point),
            _ => Some(height0),
        } {
            hs.push((at, h));
        }
        if let Ok(out) = make(&hs) {
            r = r.preview(vec![out]);
        }
        return r;
    }
    // Picking places.
    let first = st.heights.is_empty();
    let prompt = if first { "Pick a location on the curve for a height" } else { "Pick location to set another height, or press Enter if the surface should be uniform in height" };
    match &e.input {
        Input::Point { point } => {
            st.at = Some(c.closest(*point));
            let mut r = Reply::ask(format!("Height <{}>", fmt(height0)), save(&st)).want(Want::Point).with_options(options);
            let mut hs = st.heights.clone();
            hs.push((st.at.unwrap(), height0));
            if let Ok(out) = make(&hs) {
                r = r.preview(vec![out]);
            }
            r
        }
        // A height typed at the first prompt: a uniform fin at once (as before).
        Input::Text { text } if first => match typed(text) {
            Ok(h) => finish(&[(0.0, h)]),
            Err(_) => Reply::ask(prompt, save(&st)).want(Want::Point).with_options(options).refuse(format!("{text}: pick a place on the curve or type a height")),
        },
        Input::Enter if first => finish(&[(0.0, height0)]),
        // Enter after the heights: the fin; a single height is uniform.
        Input::Enter => finish(&st.heights),
        _ => {
            let mut r = Reply::ask(prompt, save(&st)).want(Want::Point).with_options(options);
            let hs = if first { vec![(0.0, height0)] } else { st.heights.clone() };
            if let Ok(out) = make(&hs) {
                r = r.preview(vec![out]);
            }
            r
        }
    }
}

fn extrude_normal(e: &Event) -> Reply {
    let h = e.number("en_height", 1.0);
    let flip = e.flag("en_flip", false);
    built(
        e,
        "Extrude Curve Normal to Surface",
        "select the curves and the surface, Enter",
        || {
            let ms = meshes(e);
            let m = ms
                .first()
                .ok_or("select the surface")?
                .mesh
                .as_ref()
                .unwrap();
            let mut out = Vec::new();
            for c in curves(e) {
                let p = resample(&dense(c), c.closed, 48);
                let mut base = Vec::new();
                let mut top = Vec::new();
                for q in &p {
                    let (s, n) = mesh_point(m, *q).ok_or("surface")?;
                    let n = if flip { scale(n, -1.0) } else { n };
                    base.push(s);
                    top.push(add(s, scale(n, h)));
                }
                if c.closed {
                    base.push(base[0]);
                    top.push(top[0]);
                }
                out.push(surface_through(&[base, top], [1, 3]).ok_or("ribbon")?);
            }
            let k = out.len();
            Ok((out, format!("{k} ribbons {} mm", fmt(h))))
        },
    )
}

/// Unfold a triangle mesh into the plane, triangle by triangle (exact for developable
/// surfaces), then relax the edge lengths a little for the others.
pub fn unfold(m: &Mesh, relax: usize) -> Vec<[f64; 2]> {
    let n = m.vertices.len();
    let mut pos: Vec<Option<[f64; 2]>> = vec![None; n];
    let mut by_edge: std::collections::HashMap<(u32, u32), Vec<usize>> = Default::default();
    for (i, t) in m.triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            by_edge.entry((a.min(b), a.max(b))).or_default().push(i);
        }
    }
    let v = |i: u32| m.vertices[i as usize];
    let place_third = |pa: [f64; 2], pb: [f64; 2], la: f64, lb: f64, side: f64| -> [f64; 2] {
        let d = ((pb[0] - pa[0]).powi(2) + (pb[1] - pa[1]).powi(2))
            .sqrt()
            .max(1e-15);
        let x = (la * la - lb * lb + d * d) / (2.0 * d);
        let y = (la * la - x * x).max(0.0).sqrt() * side;
        let ex = [(pb[0] - pa[0]) / d, (pb[1] - pa[1]) / d];
        [pa[0] + ex[0] * x - ex[1] * y, pa[1] + ex[1] * x + ex[0] * y]
    };
    let mut done = vec![false; m.triangles.len()];
    for start in 0..m.triangles.len() {
        if done[start] {
            continue;
        }
        let t = m.triangles[start];
        if pos[t[0] as usize].is_none() || pos[t[1] as usize].is_none() {
            let off = pos
                .iter()
                .flatten()
                .map(|p| p[0])
                .fold(f64::MIN, f64::max)
                .max(0.0)
                + if pos.iter().any(Option::is_some) {
                    1.0
                } else {
                    0.0
                };
            pos[t[0] as usize] = Some([off, 0.0]);
            pos[t[1] as usize] = Some([off + dist(v(t[0]), v(t[1])), 0.0]);
        }
        let mut queue = std::collections::VecDeque::from([start]);
        done[start] = true;
        while let Some(ti) = queue.pop_front() {
            let t = m.triangles[ti];
            // Place any missing vertex from a placed edge (counter-clockwise: left side).
            for k in 0..3 {
                let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                if let (Some(pa), Some(pb), None) =
                    (pos[a as usize], pos[b as usize], pos[c as usize])
                {
                    pos[c as usize] =
                        Some(place_third(pa, pb, dist(v(a), v(c)), dist(v(b), v(c)), 1.0));
                }
            }
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                for &nb in &by_edge[&(a.min(b), a.max(b))] {
                    if !done[nb] {
                        done[nb] = true;
                        queue.push_back(nb);
                    }
                }
            }
        }
    }
    let mut p: Vec<[f64; 2]> = pos.into_iter().map(|q| q.unwrap_or([0.0, 0.0])).collect();
    // Relax: pull every edge toward its 3D length.
    let edges: Vec<(u32, u32)> = by_edge.keys().copied().collect();
    for _ in 0..relax {
        let mut moved = vec![[0.0; 2]; n];
        let mut count = vec![0.0; n];
        for &(a, b) in &edges {
            let l = dist(v(a), v(b));
            let (pa, pb) = (p[a as usize], p[b as usize]);
            let d = [pb[0] - pa[0], pb[1] - pa[1]];
            let cur = (d[0] * d[0] + d[1] * d[1]).sqrt().max(1e-15);
            let f = (cur - l) / cur * 0.5;
            moved[a as usize][0] += d[0] * f;
            moved[a as usize][1] += d[1] * f;
            moved[b as usize][0] -= d[0] * f;
            moved[b as usize][1] -= d[1] * f;
            count[a as usize] += 1.0;
            count[b as usize] += 1.0;
        }
        for i in 0..n {
            if count[i] > 0.0 {
                p[i][0] += moved[i][0] / count[i];
                p[i][1] += moved[i][1] / count[i];
            }
        }
    }
    p
}

fn unroll(e: &Event) -> Reply {
    let smash = e.command == SMASH;
    let label = if smash {
        "Smash"
    } else {
        "Unroll Developable Surface"
    };
    let hint = if smash { "select surfaces, Enter" } else { "select surfaces, and curves or points on them to unroll with the surface, Enter" };
    built(e, label, hint, || {
        let mut out = Vec::new();
        let base = e
            .selection
            .iter()
            .map(|s| s.bbox[1][0])
            .fold(f64::MIN, f64::max)
            + 5.0;
        let mut x = base;
        for s in &e.selection {
            // NURBS surfaces unroll to a flat NURBS surface (Rhino's UnrollSrf result): the
            // grid unfolded triangle by triangle (edge lengths kept), then a surface through it.
            if !smash {
                if let Some(f) = s.exact.as_ref().and_then(Srf::of) {
                    // Fine unfolding (chord error ~ L·(θ/n)²/24), fitted through every 6th point.
                    let (n, step) = (192, 6);
                    let g = grid(&f, n, n);
                    let m = grid_mesh(&g);
                    let flat = unfold(&m, 0);
                    let minx = flat.iter().map(|p| p[0]).fold(f64::MAX, f64::min);
                    let miny = flat.iter().map(|p| p[1]).fold(f64::MAX, f64::min);
                    let w = flat.iter().map(|p| p[0]).fold(f64::MIN, f64::max) - minx;
                    let nv = g[0].len();
                    // Every `step`-th point, always including the last row and column.
                    let picks = |len: usize| -> Vec<usize> {
                        let mut v: Vec<usize> = (0..len).step_by(step).collect();
                        if *v.last().unwrap() != len - 1 {
                            v.push(len - 1);
                        }
                        v
                    };
                    let rows: Vec<Vec<Vec3>> = picks(g.len())
                        .into_iter()
                        .map(|i| picks(nv).into_iter().map(|j| {
                            let p = flat[i * nv + j];
                            e.plane.at(x + p[0] - minx, p[1] - miny, 0.0)
                        }).collect())
                        .collect();
                    if let Some(srf) = surface_through(&rows, [3, 3]) {
                        out.push(srf);
                        // Rhino: "Select curves or points to unroll with surface": curves and
                        // points lying on this surface come along to their places on the flat
                        // piece (each sample mapped through the unfolded grid).
                        let to_flat = |q: Vec3| -> Option<Vec3> {
                            let (a, b) = f.closest_st(q);
                            if dist(f.at_st(a, b), q) > 0.01 {
                                return None;
                            }
                            let (fi, fj) = (a * (n - 1) as f64, b * (nv - 1) as f64);
                            let (i, j) = ((fi.floor() as usize).min(n - 2), (fj.floor() as usize).min(nv - 2));
                            let (u, v) = (fi - i as f64, fj - j as f64);
                            let at = |i: usize, j: usize| flat[i * nv + j];
                            let lerp = |p: [f64; 2], q: [f64; 2], t: f64| [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
                            let p = lerp(lerp(at(i, j), at(i, j + 1), v), lerp(at(i + 1, j), at(i + 1, j + 1), v), u);
                            Some(e.plane.at(x + p[0] - minx, p[1] - miny, 0.0))
                        };
                        for o in &e.selection {
                            if std::ptr::eq(o, s) || o.exact.as_ref().and_then(Srf::of).is_some() {
                                continue;
                            }
                            match &o.exact {
                                Some(Geo::Point { point }) => {
                                    if let Some(q) = to_flat(*point) {
                                        out.push(Geo::Point { point: q });
                                    }
                                }
                                Some(_) => {
                                    let pts = dense(o);
                                    let pts = if pts.len() > 120 { resample(&pts, o.closed, 120) } else { pts };
                                    let mapped: Option<Vec<Vec3>> = pts.iter().map(|q| to_flat(*q)).collect();
                                    if let Some(c) = mapped.filter(|m| m.len() >= 2).and_then(|m| om9_addon_geom::interpolate(&m, 3.min(m.len() - 1), o.closed)) {
                                        out.push(c);
                                    }
                                }
                                None => {}
                            }
                        }
                        x += w + 5.0;
                        continue;
                    }
                }
            }
            let m: Mesh = match s.exact.as_ref().and_then(Srf::of) {
                Some(f) => grid_mesh(&grid(&f, 24, 24)),
                None => match &s.mesh {
                    Some(m) => shapes::weld(
                        &Mesh {
                            vertices: m.vertices.clone(),
                            triangles: m.triangles.clone(),
                        },
                        1e-7,
                    ),
                    None => continue,
                },
            };
            let flat = unfold(&m, if smash { 40 } else { 0 });
            let minx = flat.iter().map(|p| p[0]).fold(f64::MAX, f64::min);
            let miny = flat.iter().map(|p| p[1]).fold(f64::MAX, f64::min);
            let w = flat.iter().map(|p| p[0]).fold(f64::MIN, f64::max) - minx;
            let verts: Vec<Vec3> = flat
                .iter()
                .map(|p| e.plane.at(x + p[0] - minx, p[1] - miny, 0.0))
                .collect();
            out.push(Geo::Mesh {
                name: format!("{} flat", s.name),
                vertices: verts,
                triangles: m.triangles.clone(),
                meta: None,
                layer: None,
            });
            x += w + 5.0;
        }
        let k = out.len();
        Ok((out, format!("{k} flattened beside the selection")))
    })
}

/// Rhino 5 SoftEditSrf: Select surface, base point on it, point to move to (UDistance,
/// VDistance, FixEdges, Copy); the control points around move with a smooth fall-off and
/// the base point lands exactly; the surface follows the pointer.
fn soft_edit(e: &Event) -> Reply {
    let interactive = e.flag("_surface_interactive", false);
    if interactive && matches!(e.input,Input::Selection) && e.selection.len()==1 {
        let mut sub=e.clone();
        sub.input=Input::Start;
        return soft_edit(&sub);
    }
    let flow = Flow::new("Soft Edit Surface")
        .select_prompt("Select surface to edit")
        .point("Base point")
        .point("Point to move to")
        .choice("DirConstraint", &["None", "SrfNormal", "UTangent", "VTangent"], "None")
        .num("UDistance", e.number("se_u_distance", 5.0))
        .num("VDistance", e.number("se_v_distance", 5.0))
        .toggle("FixEdges", e.flag("se_fix_edges", false))
        .toggle("Copy", false);
    let flow = if interactive { flow.confirm("Press Enter to apply the surface edit") } else { flow };
    let make = |c: &Collected, to: Option<Vec3>| -> Result<(Selected, Geo), String> {
        let ss = nurbs_surfaces(e);
        let (sel, f) = ss.first().ok_or("select a NURBS surface")?;
        let from = c.p(0).ok_or("pick the base point")?;
        let to = c.p(1).or(to).ok_or("pick where to move it")?;
        let (a, b) = f.closest_st(from);
        let base = f.at_st(a, b);
        // Distances along the surface → parameter reach (lengths of the isocurves through it).
        let length = |dir: usize| -> f64 {
            (0..32)
                .map(|k| {
                    let (t0, t1) = (k as f64 / 32.0, (k + 1) as f64 / 32.0);
                    if dir == 0 { dist(f.at_st(t0, b), f.at_st(t1, b)) } else { dist(f.at_st(a, t0), f.at_st(a, t1)) }
                })
                .sum::<f64>()
                .max(1e-9)
        };
        let reach = [c.num(&flow, "UDistance") / length(0), c.num(&flow, "VDistance") / length(1)];
        let delta = sub(to, base);
        let tangent = |u: f64, v: f64| sub(f.at_st((a+u).min(1.), (b+v).min(1.)), f.at_st((a-u).max(0.), (b-v).max(0.)));
        let axis = match c.opt(&flow, "DirConstraint") {
            "SrfNormal" => Some(f.normal_st(a,b)),
            "UTangent" => Some(tangent(1e-5,0.)),
            "VTangent" => Some(tangent(0.,1e-5)),
            _ => None,
        };
        let delta = if let Some(dir) = axis {
            if norm(dir) < 1e-12 { return Err("undefined surface direction".into()); }
            scale(unit(dir), dot(delta, unit(dir)))
        } else { delta };
        let g = om9_addon_geom::surfedit::soft_edit(sel.exact.as_ref().unwrap(), a, b, delta, reach, c.yes(&flow, "FixEdges"))?;
        Ok(((*sel).clone(), g))
    };
    flow.step(
        e,
        &|c, h| Show { geo: make(c, h).map(|m| vec![m.1]).unwrap_or_default(), ..Default::default() },
        &|c| {
            let (sel, g) = make(c, None)?;
            if c.yes(&flow, "Copy") {
                return Ok(Reply::finish(vec![g]).say("Soft Edit Surface: copied"));
            }
            let mut r = Reply::finish(Vec::new()).say("Soft Edit Surface: moved");
            r.replace.push(Replacement { id: sel.id, geo: g });
            Ok(r)
        },
    )
}
/// CutPlane command state: the planes made so far and the points of the one being placed.
#[derive(Serialize, Deserialize, Default, Clone)]
struct CutState {
    /// Objects chosen (Enter pressed on the selection).
    #[serde(default)]
    chosen: bool,
    #[serde(default)]
    three_point: bool,
    /// Picked points of the plane in progress.
    #[serde(default)]
    pts: Vec<Vec3>,
    /// Finished planes, as their four corners.
    #[serde(default)]
    planes: Vec<[Vec3; 4]>,
}

/// Rhino 5 CutPlane: Select objects for cut plane, Start of cut plane, End of cut plane — the
/// prompts repeat for more planes, Enter stops (all planes are made then). Each plane stands
/// square to the CPlane through the line and is large enough to cut every selected object
/// (along the line and across the CPlane). 3Point: start and end of an edge, then the width
/// (a point on the far side, or typed: square up from the CPlane).
fn cutting_plane(e: &Event) -> Reply {
    let label = "Cutting Plane";
    let mut st: CutState = serde_json::from_value(e.state.clone()).unwrap_or_default();
    if matches!(e.input, Input::Start) {
        st = CutState::default();
    }
    let save = |st: &CutState| serde_json::to_value(st).unwrap_or(Value::Null);
    let n = e.plane.normal();
    if let Input::Option { name, value } = &e.input {
        if name.eq_ignore_ascii_case("3Point") {
            st.three_point = match value.as_deref() {
                Some(v) => v.eq_ignore_ascii_case("yes"),
                None => !st.three_point,
            };
            st.pts.clear();
        }
    }
    let options = |st: &CutState| vec![OptionToken::toggle("3Point", st.three_point)];
    let quad = |q: &[Vec3; 4]| surface_on_grid(&[vec![q[0], q[3]], vec![q[1], q[2]]], [1, 1]);
    // The plane through the line a → b, square to the CPlane, over the selection.
    let fitted = |a: Vec3, b: Vec3| -> Option<[Vec3; 4]> {
        let flat = |p: Vec3| sub(p, scale(n, dot(p, n)));
        let (fa, fb) = (flat(a), flat(b));
        let along = sub(fb, fa);
        let len = norm(along);
        if len < 1e-9 {
            return None;
        }
        let dir = scale(along, 1.0 / len);
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        let (mut t0, mut t1) = (0.0f64, len);
        for s in &e.selection {
            let [p, q] = s.bbox;
            for k in 0..8 {
                let c = [
                    if k & 1 == 0 { p[0] } else { q[0] },
                    if k & 2 == 0 { p[1] } else { q[1] },
                    if k & 4 == 0 { p[2] } else { q[2] },
                ];
                lo = lo.min(dot(c, n));
                hi = hi.max(dot(c, n));
                let t = dot(sub(flat(c), fa), dir);
                t0 = t0.min(t);
                t1 = t1.max(t);
            }
        }
        if lo > hi {
            (lo, hi) = (-10.0, 10.0);
        }
        let margin = (hi - lo).max(t1 - t0) * 0.05 + 1.0;
        let (a, b) = (add(fa, scale(dir, t0 - margin)), add(fa, scale(dir, t1 + margin)));
        let up = |p: Vec3, h: f64| add(p, scale(n, h));
        Some([up(a, lo - margin), up(b, lo - margin), up(b, hi + margin), up(a, hi + margin)])
    };
    // 3Point: the rectangle on the edge a → b out to the far point (or `width` straight up).
    let three = |a: Vec3, b: Vec3, far: Result<Vec3, f64>| -> Option<[Vec3; 4]> {
        let e1 = sub(b, a);
        if norm(e1) < 1e-9 {
            return None;
        }
        let u = unit(e1);
        let off = match far {
            Ok(p) => {
                let d = sub(p, a);
                sub(d, scale(u, dot(d, u)))
            }
            Err(w) => {
                let side = sub(n, scale(u, dot(n, u)));
                if norm(side) < 1e-9 {
                    return None;
                }
                scale(unit(side), w)
            }
        };
        if norm(off) < 1e-9 {
            return None;
        }
        Some([a, b, add(b, off), add(a, off)])
    };
    let made = |st: &CutState| -> Vec<Geo> { st.planes.iter().filter_map(quad).collect() };
    let ask = |st: &CutState, extra: Option<[Vec3; 4]>| -> Reply {
        let prompt = match (st.three_point, st.pts.len()) {
            (false, 0) => "Start of cut plane. Press Enter when done",
            (false, _) => "End of cut plane",
            (true, 0) => "Start of edge",
            (true, 1) => "End of edge",
            (true, _) => "Width. Press Enter to use length",
        };
        let mut pv = made(st);
        pv.extend(extra.and_then(|q| quad(&q)));
        let mut r = Reply::ask(prompt, save(st)).want(Want::Point).with_options(options(st)).preview(pv);
        r.rubber_from = st.pts.last().copied();
        r
    };
    if !st.chosen {
        let picked = !e.selection.is_empty();
        if picked && matches!(e.input, Input::Enter | Input::Start | Input::Point { .. }) {
            st.chosen = true;
        } else {
            // Any number of objects, until Enter (Rhino).
            let prompt = if picked { "Select objects for cut plane. Press Enter when done" } else { "Select objects for cut plane" };
            let r = Reply::ask(prompt, save(&st)).want(Want::Objects);
            return if matches!(e.input, Input::Enter) { r.refuse(format!("{label}: nothing is selected")) } else { r };
        }
        if !matches!(e.input, Input::Point { .. }) {
            return ask(&st, None);
        }
    }
    let finish = |st: &CutState| -> Reply {
        if st.planes.is_empty() {
            return Reply::finish(Vec::new()).say(format!("{label}: no planes"));
        }
        let k = st.planes.len();
        Reply::finish(made(st)).say(format!("{label}: {k} planes"))
    };
    match &e.input {
        Input::Point { point } => {
            st.pts.push(*point);
            let done = if st.three_point { st.pts.len() == 3 } else { st.pts.len() == 2 };
            if done {
                let q = if st.three_point { three(st.pts[0], st.pts[1], Ok(st.pts[2])) } else { fitted(st.pts[0], st.pts[1]) };
                st.pts.clear();
                match q {
                    Some(q) => st.planes.push(q),
                    None => return ask(&st, None).refuse(format!("{label}: the points are too close")),
                }
            }
            ask(&st, None)
        }
        Input::Text { text } if st.three_point && st.pts.len() == 2 => match text.trim().replace(',', ".").parse::<f64>() {
            Ok(w) => match three(st.pts[0], st.pts[1], Err(w)) {
                Some(q) => {
                    st.pts.clear();
                    st.planes.push(q);
                    ask(&st, None)
                }
                None => ask(&st, None).refuse(format!("{label}: the width must not be 0")),
            },
            Err(_) => ask(&st, None).refuse(format!("{text}: type a number")),
        },
        // Width: Enter = the edge's length.
        Input::Enter if st.three_point && st.pts.len() == 2 => {
            let w = dist(st.pts[0], st.pts[1]);
            if let Some(q) = three(st.pts[0], st.pts[1], Err(w)) {
                st.planes.push(q);
            }
            st.pts.clear();
            ask(&st, None)
        }
        Input::Enter => finish(&st),
        Input::Hover { point } => {
            let extra = match (st.three_point, st.pts.len()) {
                (false, 1) => fitted(st.pts[0], *point),
                (true, 2) => three(st.pts[0], st.pts[1], Ok(*point)),
                _ => None,
            };
            ask(&st, extra)
        }
        _ => ask(&st, None),
    }
}

/// Rhino 5 SrfSeam: Select closed surface to adjust seam, New seam location (Direction U / V,
/// the isocurve follows the pointer); exact (the closed direction's seam moved).
fn seam(e: &Event) -> Reply {
    let target = || nurbs_surfaces(e).into_iter().next();
    let closed_dir = target().map_or(0, |(_, f)| {
        if dist(f.at_st(0.0, 0.5), f.at_st(1.0, 0.5)) < 1e-6 { 0 } else { 1 }
    });
    if e.flag("_surface_interactive",false) && matches!(e.input,Input::Selection) && e.selection.len()==1 {
        let mut sub=e.clone();
        sub.input=Input::Start;
        return seam(&sub);
    }
    let flow = Flow::new("Adjust Closed Surface Seam")
        .select_prompt("Select closed surface to adjust seam")
        .point("New seam location")
        .choice("Direction", &["U", "V"], if closed_dir == 0 { "U" } else { "V" });
    let dir_of = |c: &Collected| usize::from(c.opt(&flow, "Direction") == "V");
    flow.step(
        e,
        &|c, h| Show {
            geo: match (target(), h) {
                (Some((_, f)), Some(p)) => {
                    let (a, b) = f.closest_st(p);
                    let d = dir_of(c);
                    vec![f.isocurve(d, if d == 0 { a } else { b })]
                }
                _ => vec![],
            },
            ..Default::default()
        },
        &|c| {
            let p = c.p(0).ok_or("pick the new seam location")?;
            let (sel, f) = target().ok_or("select a closed NURBS surface")?;
            let (a, b) = f.closest_st(p);
            let d = dir_of(c);
            let g = om9_addon_geom::surfedit::move_seam(sel.exact.as_ref().unwrap(), d, if d == 0 { a } else { b })?;
            let mut r = Reply::finish(Vec::new()).say("Adjust Closed Surface Seam: moved (exact)");
            r.replace.push(Replacement { id: sel.id.clone(), geo: g });
            Ok(r)
        },
    )
}
/// Rhino 5 SetSurfaceTangent: Select an untrimmed surface edge (a click near it), the base
/// point for the tangent direction, the second direction point (the surface follows the
/// pointer); the edge stays, the surface leaves it along that direction.
fn set_tangent(e: &Event) -> Reply {
    if e.flag("_surface_interactive",false) && matches!(e.input,Input::Selection)
        && e.selection.len()==1 && let Some(point)=e.pick {
        let mut sub=e.clone();
        // A face pick selects only the surface. A boundary pick also supplies
        // the edge, leaving just the base point and direction to specify.
        let on_edge = nurbs_surfaces(e).first().is_some_and(|(_,f)| {
            let (u,v) = f.closest_st(point);
            u.min(1.-u).min(v).min(1.-v) <= 0.02
        });
        sub.input=if on_edge {Input::Point { point }} else {Input::Start};
        return set_tangent(&sub);
    }
    let flow = Flow::new("Set Surface Tangent")
        .select_prompt("Select surface")
        .point("Select untrimmed surface edge")
        .point("Base point for tangent direction")
        .point("Second direction point");
    let make = |c: &Collected, to: Option<Vec3>| -> Result<(String, Geo), String> {
        let ss = nurbs_surfaces(e);
        let (sel, f) = ss.first().ok_or("select a NURBS surface")?;
        let at = c.p(0).ok_or("pick near the edge")?;
        let base = c.p(1).ok_or("pick the base point")?;
        let to = c.p(2).or(to).ok_or("pick the direction")?;
        let (dir, end) = nearest_edge(f, at);
        let g = om9_addon_geom::surfedit::set_tangent(sel.exact.as_ref().unwrap(), dir, end > 0.5, sub(to, base))?;
        Ok((sel.id.clone(), g))
    };
    flow.step(
        e,
        &|c, h| Show { geo: make(c, h).map(|m| vec![m.1]).unwrap_or_default(), ..Default::default() },
        &|c| {
            let (id, g) = make(c, None)?;
            let mut r = Reply::finish(Vec::new()).say("Set Surface Tangent: set");
            r.replace.push(Replacement { id, geo: g });
            Ok(r)
        },
    )
}

/// For tests and previews.
pub fn srf_points(g: &Geo, n: usize) -> Vec<Vec3> {
    Srf::of(g)
        .map(|s| grid(&s, n, n).into_iter().flatten().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;

/// Commands whose reply to a pointer move never reads the pointer (their preview follows their
/// state only): checked in their code, which matches no `Input::Hover` point.
const STEADY_PREVIEW: &[&str] = &[SWEEP1, SWEEP2, PROFILE_SWEEP, FOUR_PROFILE_SWEEP, MULTI_RAIL, LOFT, NETWORK, PATCH, REFIT, UNROLL, VAR_FILLET, VAR_BLEND, VAR_CHAMFER];

fn dispatch(e: &Event) -> Result<Reply, String> {
    Ok(match e.command.as_str() {
        SWEEP1 | PROFILE_SWEEP | FOUR_PROFILE_SWEEP => with_surface_edges(e, sweep1),
        SWEEP2 => with_surface_edges(e, sweep2),
        MULTI_RAIL if e.flag("_surface_interactive",false) => interaction::multi_input(e),
        MULTI_RAIL => multi_rail(e),
        PLANAR => planar(e),
        PLANE => plane(e),
        REBUILD => rebuild(e),
        BLEND => blend_srf(e),
        VAR_BLEND => variable_fillet(e),
        LOFT if e.flag("_surface_interactive", false) => with_surface_edges(e, interaction::loft_input),
        LOFT => with_surface_edges(e, loft),
        NETWORK => with_surface_edges(e, network),
        SHRINK => shrink(e),
        EDGE_CURVES => with_surface_edges(e, patch),
        PATCH => patch(e),
        UNTRIM => untrim(e),
        EXTRUDE_ALL => extrude_all(e),
        REVOLVE if e.flag("_surface_interactive",false) => interaction::revolve_input(e),
        REVOLVE => revolve(e),
        RAIL_REVOLVE => rail_revolve(e),
        TWEEN if e.flag("_surface_interactive", false) => interaction::tween_input(e),
        TWEEN => tween(e),
        FILLET | CHAMFER => fillet_srf(e),
        VAR_FILLET | VAR_CHAMFER => variable_fillet(e),
        OFFSET => offset_srf(e),
        VAR_OFFSET => variable_offset(e),
        MERGE => merge(e),
        MATCH => match_srf(e),
        DRAPE => drape(e),
        HEIGHTFIELD => heightfield(e),
        relief::EMBOSS | relief::MATRIX_ART => relief::step(e),
        texture::TEXTURE => texture::step(e),
        SPLIT_ISO if e.flag("_surface_interactive", false) => interaction::split_input(e),
        SPLIT_ISO => split(e),
        EXTEND => extend(e),
        EXTRUDE_NORMAL => {
            // The Fin state names its curve / surface; the mesh path's state is empty.
            let fin_state = e.state.get("curve").is_some() || e.state.get("surface").is_some();
            let started = e.state.is_null() || matches!(e.input, Input::Start);
            let exact = e.selection.iter().any(|s| matches!(s.exact, Some(Geo::Surface { .. })));
            if fin_state || (started && (exact || e.selection.is_empty())) {
                fin_cmd(e)
            } else {
                extrude_normal(e)
            }
        }
        UNROLL | SMASH => unroll(e),
        SOFT_EDIT => soft_edit(e),
        CUTTING_PLANE => cutting_plane(e),
        SEAM => seam(e),
        SET_TANGENT => set_tangent(e),
        REFIT => refit(e),
        other => return Err(format!("unknown command {other}")),
    })
}
