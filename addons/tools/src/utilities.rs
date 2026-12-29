// SPDX-License-Identifier: LGPL-2.1-or-later
//! The Utilities menu: edges of surfaces and solids, groups, object checks, centring and
//! small mesh repairs, as in Rhino 5 and Matrix.
use super::to_mesh;
use om9_addon_abi::session::{DrawingLayout, Event, Geo, HostOp, Input, Make2D, Reply, Replacement, Selected, TransformOp, Vec3, add, cross, dist, dot, fmt, norm, scale, sub, unit};
use om9_addon_geom::cmd::{Collected, Flow, Show};
use om9_addon_geom::edges::{self, Edge};
use om9_addon_geom::flow::Sheet;
use om9_addon_geom::mesh::{Frame, Mesh};
use om9_addon_geom::{section, shapes};

pub const SHOW_EDGES: &str = "AnalyzeEdgeToolsShowEdges";
pub const SPLIT_EDGE: &str = "AnalyzeEdgeToolsSplitEdge";
pub const MERGE_EDGE: &str = "AnalyzeEdgeToolsMergeEdge";
pub const JOIN_EDGES: &str = "AnalyzeEdgeToolsJoin2NakedEdges";
pub const UNJOIN_EDGE: &str = "AnalyzeEdgeToolsUnjoinEdge";
pub const BAD_OBJECTS: &str = "AnalyzeDiagnosticsSelectBadObjects";
pub const CHECK: &str = "AnalyzeDiagnosticsCheck";
pub const BAD_SURFACE: &str = "OthersExtractBadSurface";
pub const CENTER: &str = "AnalyzeCenterPoint";
pub const GROUP: &str = "EditGroupsGroup";
pub const UNGROUP: &str = "EditGroupsUnGroup";
pub const FILL_HOLE: &str = "MeshMeshRepairToolsFillHole";
pub const FILL_HOLES: &str = "MeshMeshRepairToolsFillHoles";
pub const ALIGN_VERTICES: &str = "MeshMeshRepairToolsAlignMeshVertices";
pub const RENDER_MESH: &str = "MeshMeshEditToolsExtractRenderMesh";
pub const MAKE_2D: &str = "DimensionMake2DDrawing";
pub const MESH_UVN: &str = "MeshApplyMeshUVN";

fn ids(c: &Collected, e: &Event) -> Vec<String> {
    c.objects(e).iter().map(|s| s.id.clone()).collect()
}

/// A command that only needs objects: it runs at once on what is already selected, else it asks
/// for them until Enter.
fn on_objects(e: &Event, label: &str, prompt: &str, run: &dyn Fn(&Collected) -> Result<Reply, String>) -> Reply {
    if matches!(e.input, Input::Start) && !e.selection.is_empty() {
        let c = Collected { objects: e.selection.iter().map(|s| s.id.clone()).collect(), ..Default::default() };
        return run(&c).unwrap_or_else(|why| { let mut r = Reply::finish(Vec::new()); r.error = Some(why); r });
    }
    Flow::new(label).objects_first(prompt).plain().step(e, &|_, _| Show::default(), &|c| run(c))
}

fn done(host: HostOp) -> Reply {
    let mut r = Reply::finish(Vec::new());
    r.host = Some(host);
    r
}

pub fn group(e: &Event) -> Reply {
    on_objects(e, "Group", "Select objects to group", &|c| {
        let ids = ids(c, e);
        if ids.len() < 2 { return Err("Group: select two objects or more".into()); }
        Ok(done(HostOp::Group { ids }))
    })
}

pub fn ungroup(e: &Event) -> Reply {
    on_objects(e, "Ungroup", "Select groups to ungroup", &|c| Ok(done(HostOp::Ungroup { ids: ids(c, e) })))
}

pub fn check(e: &Event) -> Reply {
    on_objects(e, "Check", "Select objects to check", &|c| Ok(done(HostOp::Check { ids: Some(ids(c, e)) })))
}

pub fn bad_objects(_: &Event) -> Reply {
    done(HostOp::Check { ids: None })
}

pub fn make_2d(e: &Event) -> Reply {
    let flow = Flow::new("Make 2-D Drawing").objects_first("Select objects for drawing").plain()
        .choice("Layout", &["View", "CPlane", "4ViewUSA", "4ViewEurope"], "View")
        .toggle("TangentEdges", false).toggle("HiddenLines", true).toggle("SourceLayers", false).toggle("ViewportRectangle", false)
        .confirm("Press Enter to draw, or change an option");
    flow.step(e, &|_, _| Show::default(), &|c| {
        let layout = match c.opt(&flow, "Layout") {
            "CPlane" => DrawingLayout::CPlane,
            "4ViewUSA" => DrawingLayout::ThirdAngle,
            "4ViewEurope" => DrawingLayout::FirstAngle,
            _ => DrawingLayout::View,
        };
        Ok(done(HostOp::Make2D { ids: ids(c, e), with: Make2D {
            layout, tangents: c.yes(&flow, "TangentEdges"), hidden: c.yes(&flow, "HiddenLines"), source_layers: c.yes(&flow, "SourceLayers"),
            frame: c.yes(&flow, "ViewportRectangle"),
        } }))
    })
}

// ---- edges -----------------------------------------------------------------------------------

/// A selected surface or solid with its faces and edges.
struct Body<'a> {
    s: &'a Selected,
    faces: Vec<Geo>,
    edges: Vec<Edge>,
}

impl<'a> Body<'a> {
    fn of(s: &'a Selected) -> Option<Body<'a>> {
        let faces = edges::faces(s.exact.as_ref()?)?;
        Some(Body { edges: edges::edges(&faces), faces, s })
    }
    fn picked(e: &'a Event, c: &Collected, k: usize) -> Result<(Body<'a>, Option<usize>), String> {
        let (s, at) = c.surface(e, k).ok_or("the object is no longer selected")?;
        let b = Body::of(s).ok_or("select an edge of a surface or solid, not of a mesh")?;
        let edge = at.and_then(|p| edges::nearest(&b.edges, p));
        Ok((b, edge))
    }
    fn geo(&self, faces: Vec<Geo>) -> Geo {
        if faces.len() == 1 && !self.solid() { return faces.into_iter().next().unwrap(); }
        Geo::Brep { faces, solid: self.solid(), display: None }
    }
    fn solid(&self) -> bool {
        matches!(&self.s.exact, Some(Geo::Brep { solid: true, .. }))
    }
}

/// The edges of a kind on the selected objects, as curves to draw.
fn kind_of_edges(objects: &[&Selected], kind: &str) -> (Vec<Geo>, usize) {
    let mut out = Vec::new();
    let mut n = 0;
    for s in objects {
        if let Some(b) = Body::of(s) {
            for e in &b.edges {
                let show = match kind { "All" => true, "Naked" => e.uses.len() == 1, _ => e.uses.len() > 2 };
                if show { out.push(e.curve.to_geo()); n += 1; }
            }
        } else if let Some(m) = &s.mesh {
            let weld = shapes::weld(&to_mesh(m), 1e-7);
            let m = om9_addon_abi::session::SelectedMesh { vertices: weld.vertices, triangles: weld.triangles, ..Default::default() };
            let lines = match kind {
                "All" => section::feature_edges(&m, 30.0, false),
                "Naked" => section::feature_edges(&m, 180.0, true),
                _ => crowded(&m.vertices, &m.triangles),
            };
            n += lines.len();
            out.extend(lines.into_iter().map(|l| Geo::Line { start: l[0], end: l[1] }));
        }
    }
    (out, n)
}

/// Mesh edges by how many triangles share them.
fn shared_by(t: &[[u32; 3]], want: &dyn Fn(usize) -> bool) -> Vec<(u32, u32)> {
    let mut n = std::collections::BTreeMap::<(u32, u32), usize>::new();
    for t in t { for k in 0..3 { let (a, b) = (t[k], t[(k + 1) % 3]); *n.entry((a.min(b), a.max(b))).or_default() += 1; } }
    n.into_iter().filter(|x| want(x.1)).map(|x| x.0).collect()
}

/// Mesh edges with more than two faces.
fn crowded(v: &[Vec3], t: &[[u32; 3]]) -> Vec<[Vec3; 2]> {
    shared_by(t, &|n| n > 2).into_iter().map(|(a, b)| [v[a as usize], v[b as usize]]).collect()
}

pub fn show_edges(e: &Event) -> Reply {
    let flow = Flow::new("Show Edges").objects_first("Select surfaces, polysurfaces or meshes for edge display").plain()
        .choice("Show", &["Naked", "All", "NonManifold"], "Naked").toggle("Mark", false)
        .confirm("The edges are marked in the viewports. Press Enter when done");
    let mut r = flow.step(e, &|c, _| Show { geo: kind_of_edges(&c.objects(e), c.opt(&flow, "Show")).0, ..Default::default() }, &|c| {
        let kind = c.opt(&flow, "Show");
        let (geo, n) = kind_of_edges(&c.objects(e), kind);
        // A point at the middle of every edge shown.
        let marks = if c.yes(&flow, "Mark") { geo.iter().filter_map(|g| om9_addon_geom::eval_geo(g, 0.5)).map(|p| Geo::Point { point: p }).collect() } else { Vec::new() };
        Ok(Reply::finish(marks).say(told(kind, n)))
    });
    if !r.done && r.error.is_none() && !r.preview.is_empty() || r.prompt.starts_with("The edges") {
        let kind = r.options.iter().find(|o| o.name == "Show").and_then(|o| o.value.clone()).unwrap_or_else(|| "Naked".into());
        let objects: Vec<&Selected> = e.selection.iter().collect();
        r = r.say(told(&kind, kind_of_edges(&objects, &kind).1));
    }
    r
}

fn told(kind: &str, n: usize) -> String {
    let what = match kind { "All" => "", "Naked" => "naked ", _ => "non-manifold " };
    match n { 0 => format!("No {what}edges"), 1 => format!("1 {what}edge"), _ => format!("{n} {what}edges") }
}

fn replaced(b: &Body, faces: Vec<Geo>) -> Reply {
    let mut r = Reply::finish(Vec::new());
    r.replace.push(Replacement { id: b.s.id.clone(), geo: b.geo(faces) });
    r
}

pub fn split_edge(e: &Event) -> Reply {
    let flow = Flow::new("Split Edge").no_selection().plain().edge("Select edge to split").places("Point on edge to split, Enter when done");
    let named = |w: String| format!("Split Edge: {w}");
    flow.step(e, &|c, _| {
        let geo = Body::picked(e, c, 0).ok().and_then(|(b, k)| {
            let edge = &b.edges[k?].curve;
            Some(std::iter::once(edge.to_geo()).chain(c.places.iter().map(|p| Geo::Point { point: edge.eval(edge.closest(*p)) })).collect())
        }).unwrap_or_default();
        Show { geo, ..Default::default() }
    }, &|c| {
        let (b, k) = Body::picked(e, c, 0).map_err(named)?;
        let k = k.ok_or("Split Edge: click the edge")?;
        if c.places.is_empty() { return Err("Split Edge: click the points where the edge is to be split".into()); }
        let mut faces = b.faces.clone();
        let n = edges::split(&mut faces, &b.edges[k], &c.places);
        if n == 0 { return Err("Split Edge: a point at the end of the edge does not split it".into()); }
        Ok(replaced(&b, faces).say(format!("Split Edge: {} edges", n + 1)))
    })
}

pub fn merge_edge(e: &Event) -> Reply {
    Flow::new("Merge Edge").no_selection().plain().edge("Select naked edge to merge").step(e, &|_, _| Show::default(), &|c| {
        let (b, k) = Body::picked(e, c, 0).map_err(|w| format!("Merge Edge: {w}"))?;
        let edge = &b.edges[k.ok_or("Merge Edge: click the edge")?];
        if edge.uses.len() != 1 { return Err("Merge Edge: this edge joins two faces; only naked edges merge".into()); }
        let mut faces = b.faces.clone();
        let n = edges::merge(&mut faces, edge);
        if n == 1 { return Err("Merge Edge: the edge is already merged".into()); }
        Ok(replaced(&b, faces).say(format!("Merge Edge: {n} edges are now one")))
    })
}

pub fn unjoin_edge(e: &Event) -> Reply {
    let flow = Flow::new("Unjoin Edge").no_selection().plain().edge("Select edges to unjoin").places("Select more edges to unjoin. Press Enter when done");
    let chosen = |c: &Collected| -> Result<(Body<'_>, Vec<usize>), String> {
        let (b, k) = Body::picked(e, c, 0)?;
        let mut cut: Vec<usize> = k.into_iter().chain(c.places.iter().filter_map(|p| edges::nearest(&b.edges, *p))).collect();
        cut.sort_unstable();
        cut.dedup();
        Ok((b, cut))
    };
    flow.step(e, &|c, _| {
        Show { geo: chosen(c).map(|(b, cut)| cut.iter().map(|k| b.edges[*k].curve.to_geo()).collect()).unwrap_or_default(), ..Default::default() }
    }, &|c| {
        let (b, cut) = chosen(c).map_err(|w| format!("Unjoin Edge: {w}"))?;
        if cut.iter().all(|k| b.edges[*k].uses.len() < 2) { return Err("Unjoin Edge: this edge is not joined to anything".into()); }
        let parts = edges::apart(&b.faces, &b.edges, &cut);
        if parts.len() < 2 { return Err("Unjoin Edge: the faces still hold together at other edges; select every edge round the part to take off".into()); }
        let mut r = Reply::finish(Vec::new());
        for (i, part) in parts.iter().enumerate() {
            let faces: Vec<Geo> = part.iter().map(|k| b.faces[*k].clone()).collect();
            let geo = if faces.len() == 1 { faces.into_iter().next().unwrap() } else { Geo::Brep { faces, solid: false, display: None } };
            let one = Replacement { id: b.s.id.clone(), geo };
            if i == 0 { r.replace.push(one) } else { r.copies.push(one) }
        }
        Ok(r.say(format!("Unjoin Edge: {} parts", parts.len())))
    })
}

pub fn join_edges(e: &Event) -> Reply {
    let flow = Flow::new("Join 2 Naked Edges").no_selection().plain()
        .edge("Select first naked edge to join").edge("Select second naked edge to join")
        .confirm("Press Enter to join these edges");
    let named = |w: String| format!("Join 2 Naked Edges: {w}");
    let pair = |c: &Collected| -> Result<(Body<'_>, usize, Body<'_>, usize, f64), String> {
        let ((a, i), (b, j)) = (Body::picked(e, c, 0)?, Body::picked(e, c, 1)?);
        let (i, j) = i.zip(j).ok_or("click the two edges")?;
        if a.edges[i].uses.len() != 1 || b.edges[j].uses.len() != 1 { return Err("both edges must be naked; Show Edges marks them".into()); }
        if a.s.id == b.s.id && i == j { return Err("select two different edges".into()); }
        let gap = edges::gap(&a.edges[i].curve, &b.edges[j].curve).ok_or("unable to find overlapping intervals: the edges do not run beside each other")?;
        if gap > 1.0 { return Err(format!("the edges are {} mm apart; a join that wide would leave a visible gap: close it first with Match Surface, Blend Surface or Move", fmt(gap))); }
        Ok((a, i, b, j, gap))
    };
    let mut r = flow.step(e, &|c, _| Show { geo: pair(c).map(|(a, i, b, j, _)| vec![a.edges[i].curve.to_geo(), b.edges[j].curve.to_geo()]).unwrap_or_default(), ..Default::default() }, &|c| {
        let (a, _, b, _, gap) = pair(c).map_err(named)?;
        let mut r = Reply::finish(Vec::new());
        let mut faces = a.faces.clone();
        if a.s.id != b.s.id {
            faces.extend(b.faces.clone());
            r.delete.push(b.s.id.clone());
        }
        r.replace.push(Replacement { id: a.s.id.clone(), geo: Geo::Brep { faces, solid: false, display: None } });
        r.sew_tolerance = Some(gap * 1.2 + 1e-3);
        Ok(r.say(format!("Join 2 Naked Edges: joined with a tolerance of {} mm", fmt((gap * 1e4).round() / 1e4))))
    });
    if !r.done && r.error.is_none() && r.prompt.starts_with("Press Enter") {
        let c: Collected = serde_json::from_value(r.state.clone()).unwrap_or_default();
        match pair(&c) {
            Ok((.., gap)) => r = r.say(format!("Joining these edges requires a join tolerance of {} mm", fmt((gap * 1e4).round() / 1e4))),
            Err(w) => r.error = Some(named(w)),
        }
    }
    r
}

/// Faces of a polysurface that are damaged. OM9 refuses a bad face before it is stored, so what
/// can be wrong with an object is told and nothing is taken out of a sound one.
pub fn bad_surface(e: &Event) -> Reply {
    on_objects(e, "Extract Bad Surface", "Select polysurfaces to extract bad surfaces from", &|c| {
        let mut r = Reply::finish(Vec::new());
        let mut n = 0;
        for s in c.objects(e) {
            let Some(b) = Body::of(s) else { continue };
            let bad: Vec<usize> = (0..b.faces.len()).filter(|i| broken(&b.faces[*i])).collect();
            if bad.is_empty() || bad.len() == b.faces.len() { continue; }
            n += bad.len();
            let rest: Vec<Geo> = (0..b.faces.len()).filter(|i| !bad.contains(i)).map(|i| b.faces[i].clone()).collect();
            r.replace.push(Replacement { id: s.id.clone(), geo: Geo::Brep { faces: rest, solid: false, display: None } });
            r.copies.extend(bad.iter().filter_map(|i| match &b.faces[*i] { Geo::Trimmed { surface, .. } => Some(Replacement { id: s.id.clone(), geo: (**surface).clone() }), _ => None }));
        }
        Ok(r.say(match n { 0 => "Extract Bad Surface: no bad surfaces found".into(), n => format!("Extract Bad Surface: {n} surfaces extracted") }))
    })
}

/// A face whose outline is open or lies off its surface.
fn broken(f: &Geo) -> bool {
    let Geo::Trimmed { surface, loops, .. } = f else { return false };
    let Some(s) = om9_addon_geom::nurbs::Srf::of(surface) else { return true };
    loops.iter().any(|l| {
        let ends: Option<Vec<[Vec3; 2]>> = l.iter().map(|g| Some([om9_addon_geom::eval_geo(g, 0.0)?, om9_addon_geom::eval_geo(g, 1.0)?])).collect();
        let Some(ends) = ends else { return true };
        let open = (0..ends.len()).any(|i| dist(ends[i][1], ends[(i + 1) % ends.len()][0]) > 0.02);
        open || l.iter().any(|g| om9_addon_geom::eval_geo(g, 0.5).is_none_or(|p| { let (u, v) = s.closest_st(p); dist(s.at_st(u, v), p) > 0.02 }))
    })
}

// ---- centring --------------------------------------------------------------------------------

pub fn center(e: &Event) -> Reply {
    let flow = Flow::new("Center Object").objects_first("Select objects to center").plain()
        .choice("Do", &["Center", "PointAtCenter"], "Center")
        .toggle("X", true).toggle("Y", true).toggle("Z", true)
        .choice("Space", &["World", "CPlane"], "World").toggle("Together", true)
        .confirm("Press Enter to center, or change an option");
    let plan = |c: &Collected| -> Vec<(String, Vec3, Vec3)> {
        let cplane = c.opt(&flow, "Space") == "CPlane";
        let f = if cplane { Frame::new(e.plane.origin, e.plane.normal(), e.plane.x) } else { Frame::new([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]) };
        let objects = c.objects(e);
        let mid = |b: [Vec3; 2]| scale(add(b[0], b[1]), 0.5);
        let all = objects.iter().fold([[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]], |m, s| {
            [std::array::from_fn(|i| m[0][i].min(s.bbox[0][i])), std::array::from_fn(|i| m[1][i].max(s.bbox[1][i]))]
        });
        let axes = [(c.yes(&flow, "X"), f.x), (c.yes(&flow, "Y"), f.y), (c.yes(&flow, "Z"), f.z)];
        objects.iter().map(|s| {
            let at = if c.yes(&flow, "Together") { mid(all) } else { mid(s.bbox) };
            let off = sub(at, f.origin);
            let by = axes.iter().filter(|a| a.0).fold([0.0; 3], |m, (_, d)| sub(m, scale(*d, dot(off, *d))));
            (s.id.clone(), at, by)
        }).collect()
    };
    let shift = |v: Vec3| [1.0, 0.0, 0.0, v[0], 0.0, 1.0, 0.0, v[1], 0.0, 0.0, 1.0, v[2], 0.0, 0.0, 0.0, 1.0];
    flow.step(e, &|c, _| {
        let mut points: Vec<Geo> = plan(c).into_iter().map(|(_, at, _)| Geo::Point { point: at }).collect();
        points.dedup();
        Show { geo: points, ..Default::default() }
    }, &|c| {
        let plan = plan(c);
        if c.opt(&flow, "Do") == "PointAtCenter" {
            let mut points: Vec<Geo> = plan.into_iter().map(|(_, at, _)| Geo::Point { point: at }).collect();
            points.dedup();
            return Ok(Reply::finish(points));
        }
        if !["X", "Y", "Z"].iter().any(|a| c.yes(&flow, a)) { return Err("Center Object: turn on at least one of X, Y and Z".into()); }
        Ok(Reply::finish_transform(TransformOp { matrices: Vec::new(), keep_original: false,
            per_object: plan.into_iter().map(|(id, _, by)| om9_addon_abi::session::ObjectMatrix { id, matrix: shift(by) }).collect() }))
    })
}

// ---- meshes ----------------------------------------------------------------------------------

/// The triangles that close a hole: its outline laid flat, else a fan from its middle.
fn cover(m: &mut Mesh, hole: &[u32]) {
    let p: Vec<Vec3> = hole.iter().map(|i| m.vertices[*i as usize]).collect();
    let n = p.len();
    let normal = (0..n).fold([0.0; 3], |s, i| add(s, cross(p[i], p[(i + 1) % n])));
    if norm(normal) > 1e-12 {
        let f = Frame::new(p[0], unit(normal), sub(p[1], p[0]));
        let flat: Vec<[f64; 2]> = p.iter().map(|q| { let l = f.local(*q); [l[0], l[1]] }).collect();
        let t = shapes::triangulate(&flat);
        let area = |t: &[usize; 3]| { let [a, b, c] = t.map(|i| flat[i]); ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0 };
        let all: f64 = (0..n).map(|i| { let (a, b) = (flat[i], flat[(i + 1) % n]); (a[0] * b[1] - a[1] * b[0]) / 2.0 }).sum();
        // The hole's outline runs along its neighbours' triangles; the cover runs the other way.
        if t.len() == n - 2 && (t.iter().map(|t| area(t).abs()).sum::<f64>() - all).abs() < 1e-6 * all.abs() {
            m.triangles.extend(t.iter().map(|t| if area(t) > 0.0 { [hole[t[2]], hole[t[1]], hole[t[0]]] } else { [hole[t[0]], hole[t[1]], hole[t[2]]] }));
            return;
        }
    }
    let middle = scale(p.iter().fold([0.0; 3], |s, q| add(s, *q)), 1.0 / n as f64);
    m.vertices.push(middle);
    let c = m.vertices.len() as u32 - 1;
    m.triangles.extend((0..n).map(|i| [hole[(i + 1) % n], hole[i], c]));
}

fn welded(s: &Selected) -> Option<Mesh> {
    if s.exact.is_some() { return None; }
    s.mesh.as_ref().filter(|m| !m.triangles.is_empty()).map(|m| shapes::weld(&to_mesh(m), 1e-7))
}

fn remade(s: &Selected, m: &Mesh) -> Replacement {
    Replacement { id: s.id.clone(), geo: m.clone().geo(&s.name, None, None) }
}

pub fn fill_hole(e: &Event) -> Reply {
    Flow::new("Fill Hole").no_selection().plain().object("Select edge of mesh hole to fill").step(e, &|_, _| Show::default(), &|c| {
        let (s, at) = c.surface(e, 0).ok_or("Fill Hole: the mesh is no longer selected")?;
        let mut m = welded(s).ok_or("Fill Hole: select a mesh")?;
        let holes = shapes::boundary_loops(&m);
        let far = |h: &Vec<u32>| at.map_or(0.0, |p| (0..h.len()).map(|i| {
            let (a, b) = (m.vertices[h[i] as usize], m.vertices[h[(i + 1) % h.len()] as usize]);
            let d = sub(b, a);
            dist(p, add(a, scale(d, (dot(sub(p, a), d) / dot(d, d).max(1e-300)).clamp(0.0, 1.0))))
        }).fold(f64::INFINITY, f64::min));
        let hole = holes.iter().min_by(|a, b| far(a).total_cmp(&far(b))).ok_or("Fill Hole: this mesh has no holes")?.clone();
        cover(&mut m, &hole);
        let mut r = Reply::finish(Vec::new());
        r.replace.push(remade(s, &m));
        Ok(r.say(format!("Fill Hole: filled; {} holes left", holes.len() - 1)))
    })
}

pub fn fill_holes(e: &Event) -> Reply {
    on_objects(e, "Fill Holes", "Select meshes to fill holes", &|c| {
        let mut r = Reply::finish(Vec::new());
        let (mut n, mut meshes) = (0, 0);
        for s in c.objects(e) {
            let Some(mut m) = welded(s) else { continue };
            meshes += 1;
            let holes = shapes::boundary_loops(&m);
            if holes.is_empty() { continue; }
            n += holes.len();
            for h in &holes { cover(&mut m, h); }
            r.replace.push(remade(s, &m));
        }
        if meshes == 0 { return Err("Fill Holes: select meshes".into()); }
        Ok(r.say(match n { 0 => "Fill Holes: no holes found".into(), n => format!("Fill Holes: {n} holes filled") }))
    })
}

pub fn align_vertices(e: &Event) -> Reply {
    let flow = Flow::new("Align Mesh Vertices").objects_first("Select meshes to align vertices").plain()
        .num("DistanceToAdjust", 0.001).toggle("NakedOnly", true)
        .confirm("Press Enter to align the vertices, or change an option");
    flow.step(e, &|_, _| Show::default(), &|c| {
        let tol = c.num(&flow, "DistanceToAdjust");
        if !(tol > 0.0) { return Err("Align Mesh Vertices: the distance must be more than 0".into()); }
        let mut r = Reply::finish(Vec::new());
        let mut moved = 0;
        let mut meshes = 0;
        for s in c.objects(e) {
            let Some(m) = welded(s) else { continue };
            meshes += 1;
            let naked = shared_by(&m.triangles, &|n| n == 1).into_iter().flat_map(|(a, b)| [a, b]).collect();
            let (m, n) = aligned(&m, tol, c.yes(&flow, "NakedOnly").then_some(&naked));
            if n > 0 { moved += n; r.replace.push(remade(s, &m)); }
        }
        if meshes == 0 { return Err("Align Mesh Vertices: select meshes".into()); }
        Ok(r.say(format!("Align Mesh Vertices: {moved} vertices moved")))
    })
}

/// Vertices closer than `tol` brought to one place; how many moved.
fn aligned(m: &Mesh, tol: f64, only: Option<&std::collections::BTreeSet<u32>>) -> (Mesh, usize) {
    let cell = |p: Vec3| p.map(|v| (v / tol).floor() as i64);
    let mut grid = std::collections::HashMap::<[i64; 3], Vec<u32>>::new();
    let mut to: Vec<u32> = (0..m.vertices.len() as u32).collect();
    let mut moved = 0;
    for i in 0..m.vertices.len() as u32 {
        if only.is_some_and(|o| !o.contains(&i)) { continue; }
        let p = m.vertices[i as usize];
        let k = cell(p);
        let near = (-1..=1).flat_map(|a| (-1..=1).flat_map(move |b| (-1..=1).map(move |c| [k[0] + a, k[1] + b, k[2] + c])))
            .filter_map(|k| grid.get(&k)).flatten().copied()
            .map(|j| (dist(p, m.vertices[j as usize]), j)).filter(|x| x.0 <= tol).min_by(|a, b| a.0.total_cmp(&b.0));
        match near {
            Some((_, j)) => { to[i as usize] = j; moved += 1; }
            None => grid.entry(k).or_default().push(i),
        }
    }
    let vertices = to.iter().map(|i| m.vertices[*i as usize]).collect();
    (shapes::weld(&Mesh { vertices, triangles: m.triangles.clone() }, 1e-9), moved)
}

pub fn render_mesh(e: &Event) -> Reply {
    on_objects(e, "Extract Render Mesh", "Select objects to extract render meshes from", &|c| {
        let mut r = Reply::finish(Vec::new());
        for s in c.objects(e) {
            let Some(m) = s.mesh.as_ref().filter(|m| !m.triangles.is_empty()) else { continue };
            r.copies.push(Replacement { id: s.id.clone(), geo: shapes::weld(&to_mesh(m), 1e-6).geo(&s.name, None, None) });
        }
        if r.copies.is_empty() { return Err("Extract Render Mesh: select surfaces or solids".into()); }
        let n = r.copies.len();
        Ok(r.say(format!("Extract Render Mesh: {n} meshes")))
    })
}

/// Triangles cut in four until no edge spans more than a 24th of the layout, so that a coarse
/// mesh follows the surface instead of cutting through it.
fn fine(points: &[Vec3], triangles: &[[u32; 3]], size: [f64; 2]) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let (mut p, mut t) = (points.to_vec(), triangles.to_vec());
    loop {
        let far = |a: u32, b: u32| { let d = sub(p[a as usize], p[b as usize]); (d[0].abs() / size[0]).max(d[1].abs() / size[1]) > 1.0 / 24.0 };
        if t.len() > 100_000 || !t.iter().any(|t| far(t[0], t[1]) || far(t[1], t[2]) || far(t[2], t[0])) { return (p, t); }
        let mut middles = std::collections::HashMap::<(u32, u32), u32>::new();
        let mut next = Vec::with_capacity(t.len() * 4);
        for [a, b, c] in t {
            let mut mid = |a: u32, b: u32| *middles.entry((a.min(b), a.max(b))).or_insert_with(|| {
                p.push(scale(add(p[a as usize], p[b as usize]), 0.5));
                p.len() as u32 - 1
            });
            let (x, y, z) = (mid(a, b), mid(b, c), mid(c, a));
            next.extend([[a, x, z], [x, b, y], [z, y, c], [x, y, z]]);
        }
        t = next;
    }
}

/// Meshes and points laid out flat, wrapped on a surface by its own directions.
pub fn mesh_uvn(e: &Event) -> Reply {
    let flow = Flow::new("Apply Mesh UVN").objects_first("Select meshes to apply to a surface").plain()
        .num("VerticalScale", 1.0).toggle("Copy", true).surface("Select surface");
    flow.step(e, &|_, _| Show::default(), &|c| {
        let objects: Vec<&Selected> = c.objects(e).into_iter().filter(|s| s.mesh.is_some() || s.kind == "point").collect();
        if objects.is_empty() { return Err("Apply Mesh UVN: select meshes first".into()); }
        let (s, at) = c.surface(e, 0).ok_or("Apply Mesh UVN: the surface is no longer selected")?;
        let sheet = s.exact.as_ref().and_then(|g| Sheet::of(g, at)).ok_or("Apply Mesh UVN: select a surface")?.facing_out(s.mesh.as_ref(), at);
        let f = Frame::new(e.plane.origin, e.plane.normal(), e.plane.x);
        let local: Vec<Vec<Vec3>> = objects.iter().map(|s| s.mesh.as_ref().map_or(s.points.clone(), |m| m.vertices.clone()).iter().map(|p| f.local(*p)).collect()).collect();
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in local.iter().flatten() { for i in 0..3 { lo[i] = lo[i].min(p[i]); hi[i] = hi[i].max(p[i]); } }
        if !(hi[0] - lo[0] > 1e-9 && hi[1] - lo[1] > 1e-9) { return Err("Apply Mesh UVN: the meshes have no size in the construction plane".into()); }
        let k = c.num(&flow, "VerticalScale");
        let on = |p: &Vec3| sheet.point([(p[0] - lo[0]) / (hi[0] - lo[0]), (p[1] - lo[1]) / (hi[1] - lo[1]), (p[2] - lo[2]) * k]);
        let mut r = Reply::finish(Vec::new());
        for (s, points) in objects.iter().zip(&local) {
            let one = match &s.mesh {
                Some(m) => {
                    let (points, triangles) = fine(points, &m.triangles, [hi[0] - lo[0], hi[1] - lo[1]]);
                    Replacement { id: s.id.clone(), geo: shapes::weld(&Mesh { vertices: points.iter().map(on).collect(), triangles }, 1e-7).geo(&s.name, None, None) }
                }
                None => { let Some(p) = points.first() else { continue }; Replacement { id: s.id.clone(), geo: Geo::Point { point: on(p) } } }
            };
            if c.yes(&flow, "Copy") { r.copies.push(one) } else { r.replace.push(one) }
        }
        Ok(r)
    })
}

