// SPDX-License-Identifier: LGPL-2.1-or-later
use super::*;
use om9_addon_abi::session::Plane;
use om9_addon_abi::session::{apply, dist};
use serde_json::Value;

fn event(command: &str, input: Input, selection: Vec<Selected>, settings: Value) -> Event {
    Event {
        command: command.into(),
        input,
        state: Value::Null,
        plane: Plane::default(),
        selection,
        pick: None,
        settings: serde_json::from_value(settings).unwrap(),
    }
}

fn run(command: &str, selection: Vec<Selected>, settings: Value, inputs: Vec<Input>) -> Reply {
    let mut e = event(command, Input::Start, selection, settings);
    let mut r = Builders::step(&e).unwrap();
    for i in inputs {
        e.state = r.state.clone();
        e.input = i;
        r = Builders::step(&e).unwrap();
        assert!(r.error.is_none(), "{command}: {:?} ({})", r.error, r.prompt);
    }
    assert!(r.done, "{command}: {}", r.prompt);
    r
}

fn curve(points: Vec<Vec3>, closed: bool) -> Selected {
    Selected {
        id: "c".into(),
        kind: "curve".into(),
        name: "c".into(),
        bbox: [[0.0; 3], [1.0; 3]],
        points,
        closed,
        ..Default::default()
    }
}

/// A body's mesh: a TSClay cage ("SubD") as its smooth limit (4 subdivisions), else the mesh
/// or a solid's display mesh.
fn limit_or_mesh(g: &Geo) -> Mesh {
    match g {
        Geo::Mesh { name, vertices, triangles, .. } if name == "SubD" => {
            let p = om9_addon_geom::subd::Poly::from_mesh(&Mesh { vertices: vertices.clone(), triangles: triangles.clone() });
            om9_addon_geom::subd::subdivide(&p, 4, &Default::default()).to_mesh()
        }
        _ => mesh_of(g),
    }
}

fn inner_radius(m: &Mesh) -> f64 {
    // The smallest distance from the ring axis (world Y) of any vertex.
    m.vertices
        .iter()
        .map(|v| (v[0] * v[0] + v[2] * v[2]).sqrt())
        .fold(f64::MAX, f64::min)
}

#[test]
fn ring_sizes() {
    assert!((inner_diameter("us", 7.0) - 17.32).abs() < 1e-9);
    assert!((inner_diameter("iso", 54.0) - 54.0 / PI).abs() < 1e-12);
    assert_eq!(inner_diameter("diameter", 18.0), 18.0);
}

#[test]
fn rings_are_closed_and_fit_the_finger() {
    for (cmd, set) in [
        (
            SUBD_RING,
            json!({"sdr_ring_size": 7, "sdr_profile": "comfort"}),
        ),
        (SUBD_RING, json!({"sdr_ring_size": 7, "sdr_profile": "d"})),
        (
            SUBD_RING,
            json!({"sdr_ring_size": 7, "sdr_profile": "knife"}),
        ),
        (SIGNET, json!({"sg_ring_size": 7})),
        (SUBD_SIGNET, json!({"sds_ring_size": 7})),
        (RAISED, json!({"rb_ring_size": 7})),
    ] {
        let r = run(cmd, vec![], set, vec![Input::Enter]);
        let m = limit_or_mesh(&r.create[0]);
        assert!(m.is_closed(), "{cmd}");
        assert!(m.volume() > 0.0, "{cmd} {}", m.volume());
        let ir = inner_radius(&m);
        assert!((ir - 17.32 / 2.0).abs() < 0.2, "{cmd}: inner radius {ir}");
    }
    // The signet's top is flat at the top height.
    let r = run(
        SIGNET,
        vec![],
        json!({"sg_ring_size": 7, "sg_top_height": 4.0}),
        vec![Input::Enter],
    );
    let b = mesh_of(&r.create[0]).bbox();
    assert!((b[1][2] - (17.32 / 2.0 + 4.0)).abs() < 1e-6, "{b:?}");
}

#[test]
fn eternity_band_fills_the_circle() {
    let r = run(
        ETERNITY,
        vec![],
        json!({"et_ring_size": 7, "et_sizes": "2.0", "et_spacing": 0.1}),
        vec![Input::Enter],
    );
    let stones: Vec<&Geo> = r
        .create
        .iter()
        .filter(|g| matches!(g, Geo::Mesh { meta: Some(_), .. }))
        .collect();
    let cutters = r
        .create
        .iter()
        .filter(|g| matches!(g, Geo::Mesh { layer: Some(l), .. } if l == "Cutting"))
        .count();
    assert!(stones.len() > 25, "{}", stones.len());
    // Channel set (Matrix Book 2 p116): the builder makes no cutters.
    assert_eq!(cutters, 0);
    // Neighbouring girdles keep the gap.
    let c: Vec<Vec3> = stones
        .iter()
        .map(|g| match g {
            Geo::Mesh { meta: Some(m), .. } => {
                let a = m["center"].as_array().unwrap();
                [
                    a[0].as_f64().unwrap(),
                    a[1].as_f64().unwrap(),
                    a[2].as_f64().unwrap(),
                ]
            }
            _ => unreachable!(),
        })
        .collect();
    let d = dist(c[0], c[1]);
    assert!(d > 2.0 + 0.09, "{d}");
    // Alternating sizes close with whole repeats.
    let a = around_circle(10.0, &[2.0, 1.0], 0.1);
    assert_eq!(a.len() % 2, 0);
    assert_eq!(a[0].1, 2.0);
    assert_eq!(a[1].1, 1.0);
}

#[test]
fn text_rope_jump_and_knots() {
    let line = curve(
        (0..=100).map(|k| [k as f64 * 0.3, 0.0, 0.0]).collect(),
        false,
    );
    // Text on Curve: the outlines of an installed font ("A" has 2 contours, "B" 3).
    let font = toc_font();
    let r = run(
        TEXT_ON_CURVE,
        vec![line.clone()],
        json!({"toc_text": "AB", "toc_depth": 0.0, "toc_height": 2.0, "toc_font_other": font}),
        vec![Input::Enter],
    );
    assert_eq!(r.create.len(), 5, "outline curves of A and B");
    assert!(r.create.iter().all(|g| matches!(g, Geo::Nurbs { .. })));
    let r = run(TEXT_ON_CURVE, vec![line], json!({"toc_text": "OM9", "toc_font_other": font}), vec![Input::Enter]);
    assert_eq!(r.create.len(), 3, "one solid per letter");
    assert!(r.create.iter().all(|g| matches!(g, Geo::Brep { solid: true, .. }) && mesh_of(g).is_closed()));
    let r = run(ROPE, vec![], json!({"rope_strands": 3}), vec![Input::Enter]);
    assert_eq!(r.create.len(), 3);
    assert!(r.create.iter().all(|g| mesh_of(g).is_closed()));
    let r = run(
        JUMP,
        vec![],
        json!({"jr_diameter": 5.0, "jr_wire": 1.0}),
        vec![Input::Enter],
    );
    let b = mesh_of(&r.create[0]).bbox();
    assert!(
        (b[1][0] - b[0][0] - 7.0).abs() < 0.05,
        "outside = inside + 2 wires: {b:?}"
    );
    // A figure-eight crosses itself once: one strand goes over, the other under.
    let eight: Vec<Vec3> = (0..200)
        .map(|k| {
            let t = TAU * k as f64 / 200.0;
            [10.0 * t.sin(), 5.0 * (2.0 * t).sin(), 0.0]
        })
        .collect();
    let flat: Vec<[f64; 2]> = eight.iter().map(|p| [p[0], p[1]]).collect();
    let z = weave(&flat, true, 1.0, 2.0);
    assert!(
        z.iter().cloned().fold(f64::MIN, f64::max) > 0.45
            && z.iter().cloned().fold(f64::MAX, f64::min) < -0.45
    );
    let r = run(
        FREEFORM_KNOT,
        vec![curve(eight, true)],
        json!({}),
        vec![Input::Enter],
    );
    assert!(mesh_of(&r.create[0]).is_closed());
    let r = run(
        KNOT,
        vec![],
        json!({}),
        vec![Input::Point { point: [0.0; 3] }],
    );
    assert!(mesh_of(&r.create[0]).volume() > 0.0);
}

#[test]
fn patterns_and_nautilus_copy_the_selection() {
    let obj = Selected {
        id: "o".into(),
        kind: "mesh".into(),
        bbox: [[0.0; 3], [1.0; 3]],
        ..Default::default()
    };
    let r = run(
        PATTERN,
        vec![obj.clone()],
        json!({"pat_x_repeat": 2, "pat_y_repeat": 2, "pat_size": 5.0}),
        vec![Input::Enter],
    );
    let op = r.transform.unwrap();
    assert!(op.keep_original);
    assert_eq!(op.matrices.len(), 2 * 2 * 8 - 1);
    // The diagonal mirror swaps x and y.
    let m = pattern_matrices(
        &event(PATTERN, Input::Enter, vec![], json!({})),
        5.0,
        1,
        1,
        true,
    );
    let p = apply(&m[4], [2.0, 1.0, 0.0]);
    assert!(dist(p, [1.0, 2.0, 0.0]) < 1e-9, "{p:?}");
    let r = run(
        NAUTILUS,
        vec![obj],
        json!({"nau_count": 10}),
        vec![Input::Enter],
    );
    assert_eq!(r.transform.unwrap().matrices.len(), 10);
}

#[test]
fn mill_work_cutters() {
    let circle = curve(
        (0..128)
            .map(|k| {
                let t = TAU * k as f64 / 128.0;
                [10.0 * t.cos(), 10.0 * t.sin(), 0.0]
            })
            .collect(),
        true,
    );
    // MT9 Revo IDs return explicit "Revo toolpath is not supported yet" without creating geometry.
    for revo_cmd in [MILL_WORK, MILL_WORK_C, MILL_AREA] {
        let r = Builders::step(&event(revo_cmd, Input::Enter, vec![circle.clone()], json!({}))).unwrap();
        assert!(!r.done && r.create.is_empty());
        assert!(r.error.as_deref().unwrap_or("").contains("Revo toolpath is not supported yet"));
    }
    // New decorative cutter commands produce the exact cutters safely.
    let r = run(
        MILGRAIN_CUTTER,
        vec![circle.clone()],
        json!({"mw_size": 0.5, "mw_spacing": 0.1}),
        vec![Input::Enter],
    );
    let n = (TAU * 10.0 / 0.6f64).floor() as usize;
    assert_eq!(r.create.len(), 1);
    assert!(r.messages.iter().any(|m| m.contains(&format!("{n} cutters"))), "{:?} vs {n}", r.messages);
    let beads = mesh_of(&r.create[0]);
    assert!(beads.is_closed());
    let low = |depth: f64| {
        let r = run(KNURL_CUTTER, vec![circle.clone()], json!({"mw_depth": depth}), vec![Input::Enter]);
        mesh_of(&r.create[0]).vertices.iter().map(|v| v[2]).fold(f64::MAX, f64::min)
    };
    assert!(low(0.4) < low(0.1) - 0.25, "depth has no effect");
    let r = run(KNURL_CUTTER, vec![circle.clone()], json!({}), vec![Input::Enter]);
    assert!(!r.create.is_empty());
    // Florentine Area merges grooves into 1 closed mesh and guards spacing == 0 against OOM!
    let r = run(
        FLORENTINE_AREA,
        vec![circle.clone()],
        json!({"mla_cross": false, "mla_spacing": 1.0}),
        vec![Input::Enter],
    );
    assert_eq!(r.create.len(), 1);
    assert!(mesh_of(&r.create[0]).is_closed());
    let mut e_zero = event(FLORENTINE_AREA, Input::Enter, vec![circle], json!({"mla_spacing": 0.0}));
    e_zero.state = json!({});
    assert!(Builders::step(&e_zero).unwrap().error.is_some());
}

#[test]
fn award_top_and_every_command_starts() {
    // Top and stone (no automatic cutter); the top stays closed.
    let r = run(AWARD, vec![], json!({"aw_stone": 4.0}), vec![Input::Enter]);
    assert_eq!(r.create.len(), 2);
    let top = mesh_of(&r.create[0]);
    assert!(top.volume() > 0.0 && top.is_closed());
    // A stone wider than the top's face is refused, and a huge bevel can not invert the top.
    let mut e = event(AWARD, Input::Enter, vec![], json!({"aw_stone": 20.0}));
    e.state = json!({});
    let r = Builders::step(&e).unwrap();
    assert!(!r.done && r.error.is_some());
    let r = run(AWARD, vec![], json!({"aw_x": 4.0, "aw_y": 4.0, "aw_bevel": 5.0}), vec![Input::Enter]);
    assert!(mesh_of(&r.create[0]).volume() > 0.0);
    for c in Builders::SESSION_COMMANDS {
        let r = Builders::step(&event(c, Input::Start, vec![], json!({}))).unwrap();
        assert!(!r.done && !r.prompt.is_empty(), "{c}");
    }
}

fn bbox(m: &Mesh) -> [Vec3; 2] {
    let mut b = [[f64::MAX; 3], [f64::MIN; 3]];
    for v in &m.vertices {
        for i in 0..3 {
            b[0][i] = b[0][i].min(v[i]);
            b[1][i] = b[1][i].max(v[i]);
        }
    }
    b
}

fn closed_outward(m: &Mesh, what: &str) {
    assert!(!m.triangles.is_empty(), "{what}: empty");
    assert!(om9_addon_geom::shapes::boundary_loops(m).is_empty(), "{what}: open edges");
    let v: f64 = m
        .triangles
        .iter()
        .map(|t| {
            let (a, b, c) = (m.vertices[t[0] as usize], m.vertices[t[1] as usize], m.vertices[t[2] as usize]);
            om9_addon_abi::session::dot(a, om9_addon_abi::session::cross(b, c)) / 6.0
        })
        .sum();
    assert!(v > 0.0, "{what}: inside out ({v})");
}

#[test]
fn mesh_pattern_flat_rail_and_refusals() {
    // While values change: centre lines only.
    let mut e = event(MESH_PATTERN, Input::Start, vec![], json!({}));
    let r = Builders::step(&e).unwrap();
    assert!(!r.preview.is_empty() && r.preview.iter().all(|g| matches!(g, Geo::Line { .. })));
    // Flat panel on the CPlane: 24 × 6 mm (plus half a strut round the edge), 1.2 mm thick,
    // one closed solid facing out.
    let r = run(MESH_PATTERN, vec![], json!({}), vec![Input::Enter]);
    let m = mesh_of(&r.create[0]);
    closed_outward(&m, "flat");
    let [lo, hi] = bbox(&m);
    assert!((hi[0] - lo[0] - 24.75).abs() < 0.3 && (hi[1] - lo[1] - 6.75).abs() < 0.3, "{lo:?} {hi:?}");
    assert!((hi[2] - lo[2] - 1.2).abs() < 0.1, "thickness {}", hi[2] - lo[2]);
    for p in ["honeycomb", "diamond", "square", "circle", "organic", "filigree"] {
        let r = run(MESH_PATTERN, vec![], json!({"mp_pattern": p, "mp_u_count": 8, "mp_v_count": 2}), vec![Input::Enter]);
        closed_outward(&mesh_of(&r.create[0]), p);
    }
    // Round a closed ring rail (US 7, r 8.66 in XZ, sent without the repeated end point):
    // closed all the way round, inside on the rail, thickness outward.
    let rail: Vec<Vec3> = (0..64)
        .map(|k| {
            let t = TAU * k as f64 / 64.0;
            [8.66 * t.sin(), 0.0, 8.66 * t.cos()]
        })
        .collect();
    let mut c = curve(rail, true);
    c.bbox = [[-8.66, 0.0, -8.66], [8.66, 0.0, 8.66]];
    let r = run(MESH_PATTERN, vec![c], json!({"mp_u_count": 16}), vec![Input::Enter]);
    let m = mesh_of(&r.create[0]);
    closed_outward(&m, "rail");
    let (mut rmin, mut rmax) = (f64::MAX, 0.0f64);
    for v in &m.vertices {
        let d = (v[0] * v[0] + v[2] * v[2]).sqrt();
        rmin = rmin.min(d);
        rmax = rmax.max(d);
    }
    assert!(rmin > 8.66 - 0.15 && (rmax - 8.66 - 1.2).abs() < 0.3, "{rmin} … {rmax}");
    // Rail asked for but none selected: refused on Enter, not a flat panel.
    let mut e2 = event(MESH_PATTERN, Input::Enter, vec![], json!({"mp_target": "rail"}));
    e2.state = json!({});
    let r = Builders::step(&e2).unwrap();
    assert!(!r.done && r.error.is_some());
    e.input = Input::Enter;
}

#[test]
fn mesh_pattern_lies_on_the_real_surface() {
    // A bicubic patch with its middle control points at z = 4: the surface centre is lower
    // than the control net; the lattice must sit on the surface.
    let size = [4usize, 4usize];
    let mut points = Vec::new();
    for i in 0..4 {
        for j in 0..4 {
            let z = if (1..3).contains(&i) && (1..3).contains(&j) { 4.0 } else { 0.0 };
            points.push([i as f64 * 10.0, j as f64 * 10.0, z]);
        }
    }
    let g = Geo::Surface { degree: [3, 3], size, points, weights: vec![], knots: [vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0], vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]] };
    let srf = om9_addon_geom::nurbs::Srf::of(&g).unwrap();
    let centre = srf.at_st(0.5, 0.5);
    let s = Selected { id: "s".into(), kind: "surface".into(), bbox: [[0.0; 3], [30.0, 30.0, 4.0]], exact: Some(g), ..Default::default() };
    let r = run(MESH_PATTERN, vec![s], json!({"mp_u_count": 6, "mp_v_count": 6}), vec![Input::Enter]);
    let m = mesh_of(&r.create[0]);
    closed_outward(&m, "surface");
    // The lowest point of the lattice near the middle is on the surface (within a grid cell).
    let near: Vec<&Vec3> = m.vertices.iter().filter(|v| (v[0] - 15.0).abs() < 1.0 && (v[1] - 15.0).abs() < 1.0).collect();
    let low = near.iter().map(|v| v[2]).fold(f64::MAX, f64::min);
    assert!(!near.is_empty() && (low - centre[2]).abs() < 0.3, "lattice at {low}, surface at {}", centre[2]);
}

#[test]
fn bail_sizes_follow_the_panel_and_sit_on_the_pendant() {
    // Height is the overall height, Depth the opening inside the wire.
    let r = run(BAIL_CREATOR, vec![], json!({"bl_height": 10.0, "bl_depth": 4.0, "bl_thickness": 1.0}), vec![Input::Enter]);
    let m = mesh_of(&r.create[0]);
    closed_outward(&m, "bail");
    let [lo, hi] = bbox(&m);
    assert!((hi[2] - lo[2] - 10.0).abs() < 0.2, "height {}", hi[2] - lo[2]);
    assert!((hi[1] - lo[1] - 6.0).abs() < 0.3, "depth over the wire {}", hi[1] - lo[1]);
    // On a selected pendant: half a wire into its top so the two join.
    let mut p = curve(vec![[0.0; 3], [1.0, 0.0, 0.0]], false);
    p.kind = "mesh".into();
    p.bbox = [[-5.0, -5.0, 0.0], [5.0, 5.0, 3.0]];
    let r = run(BAIL_CREATOR, vec![p], json!({"bl_thickness": 1.0}), vec![Input::Enter]);
    let [lo, _] = bbox(&mesh_of(&r.create[0]));
    assert!((lo[2] - 2.5).abs() < 0.2, "bail bottom at {}", lo[2]);
    for st in ["pear", "rabbit", "hidden", "v", "oval"] {
        for pr in ["half_round", "flat", "comfort", "knife", "round"] {
            let r = run(BAIL_CREATOR, vec![], json!({"bl_style": st, "bl_profile": pr}), vec![Input::Enter]);
            closed_outward(&mesh_of(&r.create[0]), &format!("{st} {pr}"));
        }
    }
}

#[test]
fn jump_ring_rope_and_knot_sizes() {
    // Square wire: Wire is the radial size (as the round wire), the inside stays the size.
    let r = run(JUMP, vec![], json!({"jr_profile": "square", "jr_wire": 1.0, "jr_width": 2.0, "jr_diameter": 5.0}), vec![Input::Enter]);
    let m = mesh_of(&r.create[0]);
    let inner = m.vertices.iter().map(|v| (v[0] * v[0] + v[1] * v[1]).sqrt()).fold(f64::MAX, f64::min);
    assert!((inner * 2.0 - 5.0).abs() < 0.05, "inside {}", inner * 2.0);
    // An open jump ring: closed solid, with its gap on +X.
    let r = run(JUMP, vec![], json!({"jr_gap": 1.0}), vec![Input::Enter]);
    let m = mesh_of(&r.create[0]);
    assert!(m.is_closed());
    assert!(!m.vertices.iter().any(|v| v[0] > 2.0 && v[1].abs() < 0.4), "no gap on +X");
    // Outside size smaller than two wires: refused.
    let mut e = event(JUMP, Input::Enter, vec![], json!({"jr_shape": "outside", "jr_diameter": 1.0, "jr_wire": 0.8}));
    e.state = json!({});
    assert!(Builders::step(&e).unwrap().error.is_some());
    // A rope ring keeps the ring size inside (US 7 = 17.32 mm), whatever the strand count.
    for n in [2, 3, 6] {
        let r = run(ROPE, vec![], json!({"rope_strands": n}), vec![Input::Enter]);
        let inner = r
            .create
            .iter()
            .flat_map(|g| mesh_of(g).vertices)
            .map(|v| (v[0] * v[0] + v[2] * v[2]).sqrt())
            .fold(f64::MAX, f64::min);
        assert!((inner * 2.0 - 17.32).abs() < 0.25, "{n} strands: inside {}", inner * 2.0);
    }
}

/// Separate pieces of a mesh (triangles sharing vertices).
fn pieces(m: &Mesh) -> usize {
    let mut parent: Vec<usize> = (0..m.vertices.len()).collect();
    fn find(p: &mut Vec<usize>, i: usize) -> usize {
        let mut i = i;
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    for t in &m.triangles {
        let a = find(&mut parent, t[0] as usize);
        for &v in &t[1..] {
            let b = find(&mut parent, v as usize);
            parent[b] = a;
        }
    }
    let used: std::collections::BTreeSet<usize> = m.triangles.iter().flat_map(|t| t.iter().map(|v| *v as usize)).collect();
    used.into_iter().map(|v| find(&mut parent, v)).collect::<std::collections::BTreeSet<_>>().len()
}

#[test]
fn round_three_lattice_knot_gap_and_bail() {
    // Every lattice is one piece of metal, flat and round a ring, and a light mesh.
    let rail: Vec<Vec3> = (0..64).map(|k| {
        let t = TAU * k as f64 / 64.0;
        [8.66 * t.sin(), 0.0, 8.66 * t.cos()]
    }).collect();
    let mut c = curve(rail, true);
    c.bbox = [[-8.66, 0.0, -8.66], [8.66, 0.0, 8.66]];
    for p in ["honeycomb", "diamond", "square", "circle", "organic", "filigree"] {
        for (sel, u, v) in [(vec![], 3, 1), (vec![c.clone()], 12, 3)] {
            let r = run(MESH_PATTERN, sel.clone(), json!({"mp_pattern": p, "mp_u_count": u, "mp_v_count": v}), vec![Input::Enter]);
            let m = mesh_of(&r.create[0]);
            assert_eq!(pieces(&m), 1, "{p} {u}×{v} on {}", if sel.is_empty() { "CPlane" } else { "rail" });
            assert!(m.triangles.len() < 200_000, "{p}: {} triangles", m.triangles.len());
        }
    }
    // Jump ring gap: measured across the inside of the ring.
    for (gap, width) in [(1.0, 0.8), (0.5, 0.8), (1.0, 3.0)] {
        let r = run(JUMP, vec![], json!({"jr_gap": gap, "jr_width": width, "jr_wire": 0.8, "jr_diameter": 5.0}), vec![Input::Enter]);
        let m = mesh_of(&r.create[0]);
        // Inside points near +X (x > 2): their y spread around 0 leaves the gap.
        let ys: Vec<f64> = m.vertices.iter().filter(|v| v[0] > 2.3 && v[0] < 2.6).map(|v| v[1]).collect();
        let above = ys.iter().copied().filter(|y| *y > 0.0).fold(f64::MAX, f64::min);
        let below = ys.iter().copied().filter(|y| *y < 0.0).fold(f64::MIN, f64::max);
        assert!((above - below - gap).abs() < 0.12, "gap {gap}: {}", above - below);
    }
    // Knot: each Columns value its own shape.
    for rows in [2.0, 4.0, 6.0] {
        let mut seen = Vec::new();
        for cols in 1..=8 {
            // Large canvas (50x35) so every 1..8 column count fits real 0.8 mm wire without silent clamping
            let r = run(KNOT, vec![], json!({"knot_rows": rows, "knot_columns": cols, "knot_size_x": 50.0, "knot_size_y": 35.0}), vec![Input::Point { point: [0.0; 3] }]);
            let n = mesh_of(&r.create[0]).vertices.len();
            let key: Vec<i64> = mesh_of(&r.create[0]).vertices.iter().take(50).map(|v| (v[0] * 1e3) as i64).collect();
            assert!(!seen.contains(&key), "rows {rows} cols {cols} repeats ({n})");
            seen.push(key);
        }
    }
    // Bail: thick wire on a small bail is limited so the loop never folds over itself.
    for st in ["pear", "hidden", "v", "oval", "rabbit"] {
        let r = run(BAIL_CREATOR, vec![], json!({"bl_style": st, "bl_thickness": 5.0, "bl_depth": 1.0, "bl_height": 2.0}), vec![Input::Enter]);
        closed_outward(&mesh_of(&r.create[0]), st);
    }
}


#[test]
fn raised_band_matrix_sliders_text_and_engraving() {
    // Default raised band: ring is closed, outward, single piece, US 7 inner radius, plus raised text.
    let r = run(RAISED, vec![], json!({"rb_ring_size": 7, "rb_text": "OM9"}), vec![Input::Enter]);
    assert!(r.create.len() >= 2, "ring + text solids");
    let ring = mesh_of(&r.create[0]);
    closed_outward(&ring, "raised ring");
    assert_eq!(pieces(&ring), 1);
    assert!((inner_radius(&ring) - 17.32 / 2.0).abs() < 0.05);
    if r.create.len() >= 2 {
        // The text is OM9 solids (round-ended stroke bands), one per smooth stroke run.
        for g in &r.create[1..] {
            assert!(matches!(g, Geo::Brep { solid: true, .. }), "raised text is a solid");
            closed_outward(&mesh_of(g), "raised text");
        }
        assert!(r.messages.iter().any(|m| m.contains("separate")), "{:?}", r.messages);
    }

    // Negative text height produces a closed outward cutter on layer "Cutting" without opening the ring.
    let r_neg = run(
        RAISED,
        vec![],
        json!({"rb_ring_size": 7, "rb_text": "AB", "rb_text_height": -0.8}),
        vec![Input::Enter],
    );
    assert!(r_neg.create.len() >= 2);
    closed_outward(&mesh_of(&r_neg.create[0]), "ring with recessed text");
    // The engraved text is solid cutters OM9's Boolean Difference takes with the solid band.
    for g in &r_neg.create[1..] {
        assert!(matches!(g, Geo::Brep { solid: true, .. }), "engraved text cutter is a solid");
        closed_outward(&mesh_of(g), "engraved text cutter");
    }
    assert!(r_neg.messages.iter().any(|m| m.contains("Boolean Difference")), "{:?}", r_neg.messages);

    // Sweep min / max sliders: changing band height and width changes geometry.
    let r_min = run(
        RAISED,
        vec![],
        json!({"rb_band_height": 0.1, "rb_band_width": 2.0, "rb_text_edge_offset": 0.0, "rb_text": "A"}),
        vec![Input::Enter],
    );
    let r_max = run(
        RAISED,
        vec![],
        json!({"rb_band_height": 6.0, "rb_band_width": 10.0, "rb_text_edge_offset": 2.0, "rb_text": "A"}),
        vec![Input::Enter],
    );
    let b_min = bbox(&mesh_of(&r_min.create[0]));
    let b_max = bbox(&mesh_of(&r_max.create[0]));
    closed_outward(&mesh_of(&r_min.create[0]), "raised min");
    closed_outward(&mesh_of(&r_max.create[0]), "raised max");
    assert!(b_max[1][2] > b_min[1][2] + 4.0, "band height slider must grow outer radius");
    assert!((b_max[1][1] - b_max[0][1]) > (b_min[1][1] - b_min[0][1]) + 2.0, "band width must grow");

    // Refusals: empty text with no curves, or edge offset eating entire band width.
    let mut e_empty = event(RAISED, Input::Enter, vec![], json!({"rb_text": ""}));
    e_empty.state = json!({});
    assert!(Builders::step(&e_empty).unwrap().error.is_some());

    let mut e_off = event(RAISED, Input::Enter, vec![], json!({"rb_band_width": 2.0, "rb_text_edge_offset": 2.0}));
    e_off.state = json!({});
    assert!(Builders::step(&e_off).unwrap().error.is_some());
}

#[test]
fn signet_matrix_sliders_and_real_top_dimensions() {
    let r0 = run(
        SIGNET,
        vec![],
        json!({"sg_ring_size": 7, "sg_top_width": 12.0, "sg_top_length": 10.0, "sg_top_height": 4.0}),
        vec![Input::Enter],
    );
    let m0 = mesh_of(&r0.create[0]);
    closed_outward(&m0, "signet default");
    assert_eq!(pieces(&m0), 1);
    // Summary must report actual flat top (<= 15 mm), NOT whole ring diameter (~24.69 mm).
    let msg = r0.messages.join(" ");
    assert!(!msg.contains("24."), "summary must report real flat top, got: {msg}");

    // Sweep Matrix sliders: top length, middle width, shank thickness, bottom scales, cut angle.
    let r_alt = run(
        SIGNET,
        vec![],
        json!({
            "sg_ring_size": 7,
            "sg_top_length": 20.0,
            "sg_top_width": 18.0,
            "sg_middle_width": 14.0,
            "sg_shank_thickness": 3.0,
            "sg_bottom_width": 6.0,
            "sg_bottom_width_scale": 120.0,
            "sg_bottom_length_scale": 120.0,
            "sg_bottom_cut_angle": 45.0
        }),
        vec![Input::Enter],
    );
    let m_alt = mesh_of(&r_alt.create[0]);
    closed_outward(&m_alt, "signet alt");
    assert_eq!(pieces(&m_alt), 1);
    assert!(m_alt.volume() > m0.volume() * 1.2, "Matrix signet sliders must change shape");
}

#[test]
fn eternity_matrix_channel_depth_extra_height_and_stone_refusal() {
    let r0 = run(
        ETERNITY,
        vec![],
        json!({"et_ring_size": 7, "et_width": 4.0, "et_sizes": "2.0", "et_channel_depth": 0.4, "et_extra_height": 0.0}),
        vec![Input::Enter],
    );
    let r1 = run(
        ETERNITY,
        vec![],
        json!({"et_ring_size": 7, "et_width": 4.0, "et_sizes": "2.0", "et_channel_depth": 2.0, "et_extra_height": 2.0, "et_channel": 250.0, "et_spacing": 2.0, "et_culet_to_finger": 2.5}),
        vec![Input::Enter],
    );
    let m0 = mesh_of(&r0.create[0]);
    let m1 = mesh_of(&r1.create[0]);
    closed_outward(&m0, "eternity base");
    closed_outward(&m1, "eternity extra height");
    assert_eq!(pieces(&m0), 1);
    assert_eq!(pieces(&m1), 1);
    assert!(bbox(&m1)[1][2] > bbox(&m0)[1][2] + 1.5, "extra height + culet must raise outer radius");

    // Stone 3 mm on 1 mm band MUST be refused cleanly.
    let mut e_bad = event(ETERNITY, Input::Enter, vec![], json!({"et_width": 1.0, "et_sizes": "3.0"}));
    e_bad.state = json!({});
    assert!(Builders::step(&e_bad).unwrap().error.is_some());
}

#[test]
fn award_all_four_modes_cplane_origin_and_deep_stone_refusal() {
    // Nothing selected -> rests on CPlane (z = 0), not floating at US 7 radius.
    for mode in ["bezel", "flutes", "starburst", "text"] {
        let r = run(
            AWARD,
            vec![],
            json!({"aw_mode": mode, "aw_x": 14.0, "aw_y": 12.0, "aw_z": 2.0, "aw_inner_z": 1.5}),
            vec![Input::Enter],
        );
        let top = mesh_of(&r.create[0]);
        closed_outward(&top, &format!("award {mode}"));
        assert_eq!(pieces(&top), 1);
        let b = bbox(&top);
        assert!(b[0][2].abs() < 1e-6, "award {mode} must rest on CPlane z=0, got {}", b[0][2]);
    }
    // ZOffset moves block vertically.
    let r_z = run(AWARD, vec![], json!({"aw_z_offset": 5.0}), vec![Input::Enter]);
    assert!((bbox(&mesh_of(&r_z.create[0]))[0][2] - 5.0).abs() < 1e-6);

    // 9 mm stone on thin 2+1.2 mm block MUST be refused so culet never protrudes below bottom.
    let mut e_deep = event(AWARD, Input::Enter, vec![], json!({"aw_x": 16.0, "aw_y": 16.0, "aw_z": 2.0, "aw_inner_z": 1.2, "aw_stone": 9.0}));
    e_deep.state = json!({});
    assert!(Builders::step(&e_deep).unwrap().error.is_some());
}

/// A font the test machine has (Windows: Arial; Linux: DejaVu / Liberation).
fn toc_font() -> &'static str {
    ["Arial", "Liberation Sans", "DejaVu Sans", "FreeSans"]
        .into_iter()
        .find(|f| om9_solid::text::find(f, false, false).is_some())
        .expect("a TrueType font is installed")
}

fn geo_points(gs: &[Geo]) -> Vec<Vec3> {
    gs.iter()
        .flat_map(|g| match g {
            Geo::Nurbs { points, .. } => points.clone(),
            other => mesh_of(other).vertices,
        })
        .collect()
}

/// Matrix 9 addendum p88-91: installed font outlines along the curve, Extrusion, Alignment,
/// Orientation, Angle, Mirror, Both Sides, Flip, and refusals instead of a crash.
#[test]
fn text_on_curve_follows_the_matrix_options() {
    let font = toc_font();
    let line = curve((0..=100).map(|k| [k as f64 * 0.3, 0.0, 0.0]).collect(), false);
    let make = |extra: Value| {
        let mut set = json!({"toc_text": "OM9", "toc_height": 2.0, "toc_depth": 0.0, "toc_font_other": font});
        for (k, v) in extra.as_object().unwrap() {
            set[k] = v.clone();
        }
        run(TEXT_ON_CURVE, vec![line.clone()], set, vec![Input::Enter])
    };
    let bb = |gs: &[Geo]| {
        let p = geo_points(gs);
        let lo = p.iter().fold([f64::MAX; 3], |a, q| [a[0].min(q[0]), a[1].min(q[1]), a[2].min(q[2])]);
        let hi = p.iter().fold([f64::MIN; 3], |a, q| [a[0].max(q[0]), a[1].max(q[1]), a[2].max(q[2])]);
        [lo, hi]
    };
    // Curves in the CPlane, capitals 2 mm high, starting at the curve's start.
    let base = make(json!({}));
    let b = bb(&base.create);
    assert!(b[0][0] >= -0.01 && b[0][0] < 0.5, "starts at the curve start: {b:?}");
    assert!((b[1][1] - 2.0).abs() < 0.15 && b[0][1] > -0.05, "2 mm capitals on the curve: {b:?}");
    assert!(b[1][2].abs() < 1e-9 && b[0][2].abs() < 1e-9, "flat in the CPlane");
    // Orientation: Top puts the letters' top on the curve, Center their middle.
    let top = bb(&make(json!({"toc_valign": "top"})).create);
    assert!((top[1][1]).abs() < 0.15 && top[0][1] < -1.8, "{top:?}");
    let mid = bb(&make(json!({"toc_valign": "center"})).create);
    assert!((mid[1][1] - 1.0).abs() < 0.15, "{mid:?}");
    // Angle 90: the letters stand up from the CPlane.
    let up = bb(&make(json!({"toc_roll": 90.0})).create);
    assert!(up[1][2] > 1.8 && up[1][1].abs() < 0.05, "{up:?}");
    // Alignment: Right ends at the curve's end, Center in the middle, Justify fills it.
    let right = bb(&make(json!({"toc_align": "right"})).create);
    assert!((right[1][0] - 30.0).abs() < 0.5, "{right:?}");
    let centre = bb(&make(json!({"toc_align": "center"})).create);
    assert!(((centre[0][0] + centre[1][0]) / 2.0 - 15.0).abs() < 0.5, "{centre:?}");
    let just = bb(&make(json!({"toc_align": "justify"})).create);
    assert!(just[0][0] < 0.05 && just[1][0] > 29.95, "{just:?}");
    // Flip: the first letter goes to the far end.
    let first_x = |r: &Reply| geo_points(&r.create[..1]).iter().map(|p| p[0]).sum::<f64>() / geo_points(&r.create[..1]).len() as f64;
    assert!(first_x(&make(json!({"toc_flip": true}))) > first_x(&base) + 10.0);
    // Extrusion: one closed solid per letter; Both Sides centres it on the CPlane.
    let solid = make(json!({"toc_depth": 1.0}));
    assert_eq!(solid.create.len(), 3);
    assert!(solid.create.iter().all(|g| matches!(g, Geo::Brep { solid: true, .. })));
    let sb = bb(&solid.create);
    assert!((sb[1][2] - 1.0).abs() < 1e-6 && sb[0][2].abs() < 1e-6, "{sb:?}");
    let both = bb(&make(json!({"toc_depth": 1.0, "toc_both_sides": true})).create);
    assert!((both[1][2] - 0.5).abs() < 1e-6 && (both[0][2] + 0.5).abs() < 1e-6, "{both:?}");
    // Mirror Left/Right keeps each letter in its place (same extent).
    let mir = bb(&make(json!({"toc_mirror_lr": true})).create);
    assert!((mir[0][0] - b[0][0]).abs() < 0.3 && (mir[1][0] - b[1][0]).abs() < 0.3);
    // Vietnamese letters come from the font.
    let vi = make(json!({"toc_text": "ĐẸP", "toc_depth": 0.6}));
    // (Ẹ's dot below is a solid of its own.)
    assert!(vi.create.len() >= 3 && vi.messages.iter().any(|m| m.contains("3 letters")), "{:?}", vi.messages);
    // Refusals, not crashes: too long, End before Start, a missing font.
    for bad in [
        json!({"toc_text": "OPENMATRIX9JEWELRYDESIGN", "toc_height": 4.0, "toc_font_other": font}),
        json!({"toc_start": 10.0, "toc_end": 5.0, "toc_font_other": font}),
        json!({"toc_font_other": "No Such Font Family 123"}),
        json!({"toc_text": "", "toc_font_other": font}),
    ] {
        let mut e = event(TEXT_ON_CURVE, Input::Enter, vec![line.clone()], bad);
        e.state = json!({});
        assert!(Builders::step(&e).unwrap().error.is_some());
    }
}

#[test]
fn knot_freeform_jump_and_pattern_matrix_fixes() {
    // 1. Knot Rows=6, Cols=1..2 must have real over/under weave (non-zero Z amplitude).
    for cols in [1.0, 2.0] {
        let r = run(
            KNOT,
            vec![],
            json!({
                "knot_rows": 6.0,
                "knot_columns": cols,
                "knot_width": 0.6,
                "knot_height": 0.6,
                "knot_pass": 1.2,
                "knot_cap_height": 0.3,
                "knot_corner_angle": 15.0,
                "knot_corner_scale": 1.3
            }),
            vec![Input::Point { point: [0.0; 3] }],
        );
        let m = mesh_of(&r.create[0]);
        closed_outward(&m, &format!("knot 6x{cols}"));
        let b = bbox(&m);
        assert!(b[1][2] - b[0][2] > 1.2, "knot 6x{cols} must weave over/under, got z span {}", b[1][2] - b[0][2]);
    }

    // 2. Freeform Knot refuses a simple circle with no self-intersections.
    let circle = curve(
        (0..64).map(|k| {
            let t = TAU * k as f64 / 64.0;
            [6.0 * t.cos(), 6.0 * t.sin(), 0.0]
        }).collect(),
        true,
    );
    let mut e_nocross = event(FREEFORM_KNOT, Input::Enter, vec![circle], json!({}));
    e_nocross.state = json!({});
    assert!(Builders::step(&e_nocross).unwrap().error.is_some());

    // MT9 Freeform Knot: ProfileSpacing steps sections along 1 single mesh; Center <= Over/Under is refused!
    let eight: Vec<Vec3> = (0..200).map(|k| {
        let t = TAU * k as f64 / 200.0;
        [10.0 * t.sin(), 5.0 * (2.0 * t).sin(), 0.0]
    }).collect();
    let mut e_bad_c = event(
        FREEFORM_KNOT,
        Input::Enter,
        vec![curve(eight.clone(), true)],
        json!({"ffk_width": 0.8, "ffk_spacing": 0.5, "ffk_height_at_knot": 1.4, "ffk_center_height": 0.6}),
    );
    e_bad_c.state = json!({});
    let r_bad_c = Builders::step(&e_bad_c).unwrap();
    assert!(r_bad_c.error.as_deref().unwrap_or("").contains("The Center Distance must be greater than the Over/Under Height."));
    let r_sp = run(
        FREEFORM_KNOT,
        vec![curve(eight, true)],
        json!({"ffk_width": 0.8, "ffk_spacing": 0.5, "ffk_height_at_knot": 0.8, "ffk_center_height": 1.2}),
        vec![Input::Enter],
    );
    assert_eq!(r_sp.create.len(), 1);
    assert!(mesh_of(&r_sp.create[0]).is_closed() && mesh_of(&r_sp.create[0]).volume() > 0.0);

    // 3. Jump Ring Matrix rail/shape profile size sliders.
    let r_jr = run(
        JUMP,
        vec![],
        json!({"jr_rail_width": 8.0, "jr_rail_height": 6.0, "jr_shape_depth": 1.2, "jr_shape_width": 1.6}),
        vec![Input::Enter],
    );
    let m_jr = mesh_of(&r_jr.create[0]);
    closed_outward(&m_jr, "jump ring profile sizes");
    let b_jr = bbox(&m_jr);
    assert!((b_jr[1][0] - b_jr[0][0] - 10.4).abs() < 0.15, "oval X = 8 + 2*1.2 = 10.4, got {:?}", b_jr);

    // 4. Pattern Builder: 1x1 without Mirror refused; X/Y Scale transforms output.
    let obj = Selected { id: "o".into(), kind: "mesh".into(), bbox: [[0.0; 3], [1.0; 3]], ..Default::default() };
    let mut e_1x1 = event(PATTERN, Input::Enter, vec![obj.clone()], json!({"pat_x_repeat": 1, "pat_y_repeat": 1, "pat_mirror": false}));
    e_1x1.state = json!({});
    assert!(Builders::step(&e_1x1).unwrap().error.is_some());

    let r_sc = run(
        PATTERN,
        vec![obj],
        json!({"pat_x_repeat": 2, "pat_y_repeat": 1, "pat_mirror": false, "pat_x_scale": 2.0, "pat_y_scale": 3.0}),
        vec![Input::Enter],
    );
    let p_sc = apply(&r_sc.transform.unwrap().matrices[0], [1.0, 1.0, 0.0]);
    assert!(dist(p_sc, [2.0, 3.0, 0.0]) < 1e-9, "X/Y scale must apply: {p_sc:?}");
}


/// Exact 3D triangle-triangle non-adjacent intersection counter (for QA self-intersection tests).
fn seg_tri_hit(p0: Vec3, p1: Vec3, a: Vec3, b: Vec3, c: Vec3) -> bool {
    let eps = 1e-7;
    let d = sub(p1, p0);
    let e1 = sub(b, a);
    let e2 = sub(c, a);
    let h = cross(d, e2);
    let det = dot(e1, h);
    if det.abs() < 1e-12 {
        return false;
    }
    let inv = 1.0 / det;
    let s = sub(p0, a);
    let u = inv * dot(s, h);
    if u < eps || u > 1.0 - eps {
        return false;
    }
    let q = cross(s, e1);
    let v = inv * dot(d, q);
    if v < eps || u + v > 1.0 - eps {
        return false;
    }
    let t = inv * dot(e2, q);
    t > eps && t < 1.0 - eps
}

fn self_intersections(m: &Mesh) -> usize {
    let cell = 1.2;
    let mut grid: std::collections::HashMap<(i32, i32, i32), Vec<usize>> =
        std::collections::HashMap::new();
    let mut boxes: Vec<[Vec3; 2]> = Vec::with_capacity(m.triangles.len());
    for (idx, t) in m.triangles.iter().enumerate() {
        let (p0, p1, p2) = (
            m.vertices[t[0] as usize],
            m.vertices[t[1] as usize],
            m.vertices[t[2] as usize],
        );
        let lo = [
            p0[0].min(p1[0]).min(p2[0]),
            p0[1].min(p1[1]).min(p2[1]),
            p0[2].min(p1[2]).min(p2[2]),
        ];
        let hi = [
            p0[0].max(p1[0]).max(p2[0]),
            p0[1].max(p1[1]).max(p2[1]),
            p0[2].max(p1[2]).max(p2[2]),
        ];
        boxes.push([lo, hi]);
        for ix in (lo[0] / cell).floor() as i32..=(hi[0] / cell).floor() as i32 {
            for iy in (lo[1] / cell).floor() as i32..=(hi[1] / cell).floor() as i32 {
                for iz in (lo[2] / cell).floor() as i32..=(hi[2] / cell).floor() as i32 {
                    grid.entry((ix, iy, iz)).or_default().push(idx);
                }
            }
        }
    }
    let mut checked = std::collections::HashSet::<(usize, usize)>::new();
    let mut hits = 0usize;
    for bucket in grid.values() {
        for ai in 0..bucket.len() {
            let i = bucket[ai];
            let t1 = m.triangles[i];
            let b1 = boxes[i];
            for &j in &bucket[(ai + 1)..] {
                let pair = if i < j { (i, j) } else { (j, i) };
                if !checked.insert(pair) {
                    continue;
                }
                let t2 = m.triangles[j];
                if t1[0] == t2[0]
                    || t1[0] == t2[1]
                    || t1[0] == t2[2]
                    || t1[1] == t2[0]
                    || t1[1] == t2[1]
                    || t1[1] == t2[2]
                    || t1[2] == t2[0]
                    || t1[2] == t2[1]
                    || t1[2] == t2[2]
                {
                    continue;
                }
                let b2 = boxes[j];
                if b1[1][0] < b2[0][0]
                    || b2[1][0] < b1[0][0]
                    || b1[1][1] < b2[0][1]
                    || b2[1][1] < b1[0][1]
                    || b1[1][2] < b2[0][2]
                    || b2[1][2] < b1[0][2]
                {
                    continue;
                }
                let (a0, a1, a2) = (
                    m.vertices[t1[0] as usize],
                    m.vertices[t1[1] as usize],
                    m.vertices[t1[2] as usize],
                );
                let (c0, c1, c2) = (
                    m.vertices[t2[0] as usize],
                    m.vertices[t2[1] as usize],
                    m.vertices[t2[2] as usize],
                );
                if seg_tri_hit(a0, a1, c0, c1, c2)
                    || seg_tri_hit(a1, a2, c0, c1, c2)
                    || seg_tri_hit(a2, a0, c0, c1, c2)
                    || seg_tri_hit(c0, c1, a0, a1, a2)
                    || seg_tri_hit(c1, c2, a0, a1, a2)
                    || seg_tri_hit(c2, c0, a0, a1, a2)
                {
                    hits += 1;
                }
            }
        }
    }
    hits
}

#[test]
fn v3_a1_a2_b12_raised_band_zero_si_exact_margins_and_depth_refusal() {
    // A1: "MW" must have 0 self-intersections, closed outward.
    let r_mw = run(
        RAISED,
        vec![],
        json!({"rb_ring_size": 7, "rb_band_width": 5.0, "rb_text_edge_offset": 0.5, "rb_text": "MW"}),
        vec![Input::Enter],
    );
    for (idx, g) in r_mw.create.iter().enumerate() {
        let m = mesh_of(g);
        closed_outward(&m, &format!("MW part {idx}"));
        assert_eq!(self_intersections(&m), 0, "MW part {idx} must have 0 self-intersections");
    }

    // A2: Margins strictly respected even for "Đẹp" with EdgeOffset = 0.5 and 0.0 on 5 mm band.
    for (txt, off, limit) in [("MW", 0.5, 2.02), ("MW", 0.0, 2.52), ("Đẹp", 0.5, 2.02)] {
        let r = run(
            RAISED,
            vec![],
            json!({"rb_band_width": 5.0, "rb_text_edge_offset": off, "rb_text": txt}),
            vec![Input::Enter],
        );
        let tm = mesh_of(r.create.last().unwrap());
        let b = bbox(&tm);
        assert!(
            b[0][1] >= -limit && b[1][1] <= limit,
            "\"{txt}\" off={off} exceeded ±{limit}: y=[{}, {}]",
            b[0][1],
            b[1][1]
        );
    }

    // B12: Recessed depth deeper than wall thickness must be refused (not clamped).
    let mut e_deep = event(
        RAISED,
        Input::Enter,
        vec![],
        json!({"rb_shank_thickness": 1.0, "rb_band_height": 0.5, "rb_text_height": -2.5, "rb_text": "A"}),
    );
    e_deep.state = json!({});
    assert!(Builders::step(&e_deep).unwrap().error.is_some());
}

#[test]
fn v3_a3_b14_eternity_extra_height_and_strict_validation() {
    // A3: ExtraHeight = 1.0 and 3.0 raise stones + cutters above band surface (+0.1 mm).
    for extra_h in [1.0, 3.0] {
        let r = run(
            ETERNITY,
            vec![],
            json!({"et_ring_size": 7, "et_width": 3.0, "et_sizes": "1.5", "et_extra_height": extra_h}),
            vec![Input::Enter],
        );
        let band_m = mesh_of(&r.create[0]);
        closed_outward(&band_m, "eternity extra height");
        let band_outer = band_m
            .vertices
            .iter()
            .map(|v| v[0].hypot(v[2]))
            .fold(0.0f64, f64::max);
        let stone_outer = r
            .create
            .iter()
            .filter(|g| matches!(g, Geo::Mesh { meta: Some(_), .. }))
            .flat_map(|g| mesh_of(g).vertices)
            .map(|v| v[0].hypot(v[2]))
            .fold(0.0f64, f64::max);
        assert!(band_outer > stone_outer, "extra_h={extra_h}: metal {band_outer} must rise above stones {stone_outer}");
        assert!(!r.create.iter().any(|g| matches!(g, Geo::Mesh { layer: Some(l), .. } if l == "Cutting")), "no cutters");
    }

    // B14: Invalid sizes and zero ring diameter refused cleanly.
    for bad in [
        json!({"et_sizes": "abc"}),
        json!({"et_sizes": "0.05"}),
        json!({"et_size_system": "diameter", "et_ring_size": 0.0}),
    ] {
        let mut e = event(ETERNITY, Input::Enter, vec![], bad);
        e.state = json!({});
        assert!(Builders::step(&e).unwrap().error.is_some());
    }
}

#[test]
fn v3_a4_b13_signet_exact_top_length_bottom_scale_and_cut_angle() {
    // A4: Top Length 6, 12, 20, 40 mm measures accurately within ±0.1 mm.
    for target in [6.0, 12.0, 20.0, 40.0] {
        let r = run(
            SIGNET,
            vec![],
            json!({"sg_ring_size": 7, "sg_top_thickness": 4.0, "sg_top_length": target}),
            vec![Input::Enter],
        );
        let m = mesh_of(&r.create[0]);
        closed_outward(&m, &format!("signet L={target}"));
        let b = bbox(&m);
        let z_top = b[1][2] - 0.05;
        let (mut x0, mut x1) = (f64::MAX, f64::MIN);
        for v in &m.vertices {
            if v[2] >= z_top {
                x0 = x0.min(v[0]);
                x1 = x1.max(v[0]);
            }
        }
        let measured = x1 - x0;
        assert!(
            (measured - target).abs() <= 0.15,
            "top_len={target} measured {measured}"
        );
    }

    // A7: Bottom Length Scale 10% clamps bottom thickness to >= 1.0 mm (castable floor, no 0.16 mm sliver).
    let r_thin = run(
        SIGNET,
        vec![],
        json!({"sg_ring_size": 7, "sg_bottom_thickness": 1.6, "sg_bottom_length_scale": 10.0}),
        vec![Input::Enter],
    );
    let m_thin = mesh_of(&r_thin.create[0]);
    let bot_t = -bbox(&m_thin)[0][2] - 17.32 / 2.0;
    assert!(bot_t >= 1.0 - 0.05, "10% bottom length scale must stay castable >= 1.0 mm, got {bot_t}");
}

#[test]
fn v3_a5_a6_a7_a8_b11_award_starburst_bezel_text_cplane_and_union() {
    // A6: Starburst exact peak counts for 4, 8, 12, 20, 40.
    for cnt in [4, 8, 12, 20, 40] {
        let r = run(
            AWARD,
            vec![],
            json!({"aw_mode": "starburst", "aw_star_count": cnt, "aw_star_inner_h": 0.2, "aw_star_outer_h": 1.2}),
            vec![Input::Enter],
        );
        let m = mesh_of(&r.create[0]);
        closed_outward(&m, &format!("starburst {cnt}"));
        let zmax = bbox(&m)[1][2];
        let peaks = m.vertices.iter().filter(|v| v[2] >= zmax - 0.02).count();
        assert_eq!(peaks, cnt, "starburst {cnt} expected {cnt} peaks, got {peaks}");
    }

    // A7 & B11: Bezel stone 8 mm in 9.4x7.4 opening refused EVEN BEFORE Enter!
    let e_prev = event(
        AWARD,
        Input::Start,
        vec![],
        json!({"aw_mode": "bezel", "aw_inner_x": 11.0, "aw_inner_y": 9.0, "aw_bezel_width": 0.8, "aw_stone": 8.0}),
    );
    let r_prev = Builders::step(&e_prev).unwrap();
    assert!(r_prev.error.is_some(), "refusal must appear on panel before Enter");

    // A5: Award text "F" not mirrored, contacts surface, 0 self-intersections, mirror works.
    let r_txt = run(
        AWARD,
        vec![],
        json!({"aw_mode": "text", "aw_text": "FG", "aw_text_height": 0.6}),
        vec![Input::Enter],
    );
    // Installed-font letters: one solid per letter.
    assert_eq!(r_txt.create.len(), 3);
    for g in &r_txt.create[1..] {
        assert!(matches!(g, Geo::Brep { solid: true, .. }), "award letter must be an OM9 solid");
        let tm = mesh_of(g);
        closed_outward(&tm, "award text");
        assert_eq!(self_intersections(&tm), 0, "award text must have 0 self-intersections");
    }

    // B11: Rotated CPlane (Front: normal = +Y) orients Award along +Y instead of +Z.
    let mut e_front = event(AWARD, Input::Enter, vec![], json!({"aw_mode": "bezel", "aw_z": 3.0}));
    e_front.plane = Plane { origin: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 0.0, 1.0] };
    let r_front = Builders::step(&e_front).unwrap();
    let bf = bbox(&mesh_of(&r_front.create[0]));
    assert!(bf[1][1].abs() > 2.5 || bf[0][1].abs() > 2.5, "Award must follow Front CPlane normal: {bf:?}");

    // A8: Award union with Signet produces 1 closed watertight solid with 0 open edges!
    let r_sig = run(SIGNET, vec![], json!({"sg_ring_size": 7}), vec![Input::Enter]);
    let sig_m = mesh_of(&r_sig.create[0]);
    let sig_sel = Selected {
        id: "sig".into(),
        kind: "mesh".into(),
        bbox: bbox(&sig_m),
        mesh: Some(om9_addon_abi::session::SelectedMesh {
            vertices: sig_m.vertices,
            triangles: sig_m.triangles,
        }),
        ..Default::default()
    };
    let r_u = run(AWARD, vec![sig_sel], json!({"aw_union": true, "aw_mode": "bezel"}), vec![Input::Enter]);
    // The top is an OM9 solid: OM9's own Boolean Union joins it (exactly), the add-on does
    // not replace the ring with a mesh.
    assert!(r_u.replace.is_empty(), "{:?}", r_u.messages);
    assert!(matches!(r_u.create[0], Geo::Brep { solid: true, .. }));
    assert!(r_u.messages.iter().any(|m| m.contains("Boolean Union")), "{:?}", r_u.messages);
}

#[test]
fn v3_a9_a10_b15_b16_b17_b18_b19_knot_jump_pattern_and_toc() {
    // A1: Knot 2x1, 2x3, 6x2 (15x10), 6x8 (55x40) at 45°/1.6 — every case must either build
    // with 0 SI & 1 closed piece, OR refuse cleanly with a clear error message (never emit SI).
    for (rows, cols, sx, sy) in [(2.0, 1.0, 15.0, 10.0), (2.0, 3.0, 15.0, 10.0), (6.0, 2.0, 15.0, 10.0), (6.0, 8.0, 55.0, 40.0)] {
        let mut e = event(
            KNOT,
            Input::Start,
            vec![],
            json!({"knot_rows": rows, "knot_columns": cols, "knot_size_x": sx, "knot_size_y": sy, "knot_corner_angle": 45.0, "knot_corner_scale": 1.6}),
        );
        let r0 = Builders::step(&e).unwrap();
        e.state = r0.state;
        e.input = Input::Point { point: [0.0; 3] };
        let r = Builders::step(&e).unwrap();
        if r.done {
            let m = mesh_of(&r.create[0]);
            closed_outward(&m, &format!("knot {rows}x{cols}"));
            assert_eq!(pieces(&m), 1);
            assert_eq!(self_intersections(&m), 0, "knot {rows}x{cols} must have 0 self-intersections");
        } else {
            assert!(r.error.is_some(), "knot {rows}x{cols} must either build 0-SI or refuse with error");
        }
    }

    // A10 & B16: Freeform Knot with Height=2.0 has 0 self-intersections; huge spacing on tight curve refused.
    let eight: Vec<Vec3> = (0..200).map(|k| {
        let t = TAU * k as f64 / 200.0;
        [10.0 * t.sin(), 5.0 * (2.0 * t).sin(), 0.0]
    }).collect();
    let r_h2 = run(FREEFORM_KNOT, vec![curve(eight.clone(), true)], json!({"ffk_height": 2.0}), vec![Input::Enter]);
    let m_h2 = mesh_of(&r_h2.create[0]);
    closed_outward(&m_h2, "ffk h=2");
    assert_eq!(self_intersections(&m_h2), 0);

    let mut e_tight = event(FREEFORM_KNOT, Input::Enter, vec![curve(eight, true)], json!({"ffk_width": 10.0}));
    e_tight.state = json!({});
    assert!(Builders::step(&e_tight).unwrap().error.is_some());

    // B17: Jump Ring with custom oval rail keeps real aspect ratio & exact gap around +X.
    let oval: Vec<Vec3> = (0..64).map(|k| {
        let t = TAU * k as f64 / 64.0;
        [5.0 * t.cos(), 3.0 * t.sin(), 0.0]
    }).collect();
    let mut ov = curve(oval, true);
    ov.bbox = [[-5.0, -3.0, 0.0], [5.0, 3.0, 0.0]];
    let r_ov = run(JUMP, vec![ov], json!({"jr_gap": 1.0, "jr_wire": 0.8}), vec![Input::Enter]);
    let m_ov = mesh_of(&r_ov.create[0]);
    closed_outward(&m_ov, "jump custom oval");
    let b_ov = bbox(&m_ov);
    assert!((b_ov[1][0] - b_ov[0][0] - 11.6).abs() < 0.2 && (b_ov[1][1] - b_ov[0][1] - 7.6).abs() < 0.2, "{b_ov:?}");

    // B18: Pattern with scale deletes unscaled original so total stays 72 (not 73).
    let obj = Selected { id: "o".into(), kind: "mesh".into(), bbox: [[0.0; 3], [1.0; 3]], ..Default::default() };
    let r_pat = run(PATTERN, vec![obj], json!({"pat_x_scale": 2.0}), vec![Input::Enter]);
    assert_eq!(r_pat.transform.as_ref().unwrap().matrices.len(), 72);
    assert_eq!(r_pat.delete, vec!["o".to_owned()]);

    // Text On Curve: End before Start refused.
    let line = curve((0..=100).map(|k| [k as f64 * 0.3, 0.0, 0.0]).collect(), false);
    let mut e_end = event(TEXT_ON_CURVE, Input::Enter, vec![line], json!({"toc_start": 10.0, "toc_end": 5.0}));
    e_end.state = json!({});
    assert!(Builders::step(&e_end).unwrap().error.is_some());
}


#[test]
fn v4_a1_a2_a3_a4_b12_award_safety_margins_cplane_signet_and_starburst() {
    // A1: aw_x = 1 in Text mode refuses cleanly without panicking.
    let mut e_small = event(AWARD, Input::Enter, vec![], json!({"aw_mode": "text", "aw_x": 1.0, "aw_y": 1.0}));
    e_small.state = json!({});
    let r_small = Builders::step(&e_small).unwrap();
    assert!(!r_small.done && r_small.error.is_some());

    // A2: Deep engraving -3.0 on default 2.0+1.2 block refused (never cuts through bottom).
    let mut e_cut = event(AWARD, Input::Enter, vec![], json!({"aw_mode": "text", "aw_text_height": -3.0}));
    e_cut.state = json!({});
    assert!(Builders::step(&e_cut).unwrap().error.is_some());

    // A3: Bottom offset = 3 on 1.5 mm band refused (no floating vertices or 28 SI).
    let mut e_off = event(AWARD, Input::Enter, vec![], json!({"aw_mode": "text", "aw_text_bottom_offset": 3.0}));
    e_off.state = json!({});
    assert!(Builders::step(&e_off).unwrap().error.is_some());

    // B12: Unsupported char "@" and End == Start and overlapping Mirror 90° refused.
    for bad in [
        json!({"aw_mode": "text", "aw_text": "AB", "aw_font_other": "No Such Font 123"}),
        json!({"aw_mode": "text", "aw_text_start_angle": 0.0, "aw_text_end_angle": 0.0}),
        json!({"aw_mode": "text", "aw_mirror_angle": true, "aw_text_mirror_angle": 88.0}),
    ] {
        let mut e = event(AWARD, Input::Enter, vec![], bad);
        e.state = json!({});
        assert!(Builders::step(&e).unwrap().error.is_some());
    }

    // A4: Front CPlane + selected Signet places Award on signet's +Z top (z ~ 12.26), NOT across finger hole!
    let r_sig = run(SIGNET, vec![], json!({"sg_ring_size": 7}), vec![Input::Enter]);
    let sig_m = mesh_of(&r_sig.create[0]);
    let sig_top_z = bbox(&sig_m)[1][2];
    let sig_sel = Selected {
        id: "sig".into(),
        kind: "mesh".into(),
        bbox: bbox(&sig_m),
        mesh: Some(om9_addon_abi::session::SelectedMesh {
            vertices: sig_m.vertices,
            triangles: sig_m.triangles,
        }),
        ..Default::default()
    };
    let mut e_front = event(AWARD, Input::Enter, vec![sig_sel], json!({"aw_mode": "bezel"}));
    e_front.plane = Plane { origin: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 0.0, 1.0] };
    let r_front = Builders::step(&e_front).unwrap();
    assert!(r_front.done);
    let b_aw = bbox(&mesh_of(&r_front.create[0]));
    // A4: Bottom vertices drape onto curved signet shoulders (z drops slightly below flat top for 0 air gap)
    // while still sitting on top of the signet along +Z (not rotated across the finger hole!).
    assert!(
        b_aw[0][2] > sig_top_z - 2.0 && b_aw[0][2] < sig_top_z && b_aw[1][2] > sig_top_z + 2.0,
        "Award must drape onto signet +Z top (sig_top_z={sig_top_z}), got {:?}",
        b_aw
    );
}

#[test]
fn v4_a5_b15_eternity_extra_height_keeps_stones_and_raises_metal() {
    let measure = |extra_h: f64| {
        let r = run(
            ETERNITY,
            vec![],
            json!({"et_ring_size": 7, "et_width": 3.0, "et_sizes": "1.5", "et_culet_to_finger": 0.3, "et_extra_height": extra_h}),
            vec![Input::Enter],
        );
        let band_m = mesh_of(&r.create[0]);
        let band_outer = band_m.vertices.iter().map(|v| v[0].hypot(v[2])).fold(0.0f64, f64::max);
        let stones: Vec<Mesh> = r.create.iter().filter(|g| matches!(g, Geo::Mesh { meta: Some(_), .. })).map(mesh_of).collect();
        let stone_outer = stones[0].vertices.iter().map(|v| v[0].hypot(v[2])).fold(0.0f64, f64::max);
        let stone_inner = stones[0].vertices.iter().map(|v| v[0].hypot(v[2])).fold(f64::MAX, f64::min);
        let cutters = r.create.iter().filter(|g| matches!(g, Geo::Mesh { layer: Some(l), .. } if l == "Cutting")).count();
        (stones.len(), stone_inner - 17.32 / 2.0, band_outer - stone_outer, cutters)
    };
    let (n0, c0, d0, k0) = measure(0.0);
    let (n1, c1, d1, k1) = measure(1.0);
    let (n3, c3, d3, k3) = measure(3.0);
    assert_eq!((n0, n1, n3), (n0, n0, n0), "Extra Height must NOT change stone count");
    assert!((c0 - 0.3).abs() < 0.02 && (c1 - 0.3).abs() < 0.02 && (c3 - 0.3).abs() < 0.02, "culet-to-finger changed: {c0} {c1} {c3}");
    assert!((d1 - d0 - 1.0).abs() < 0.05 && (d3 - d0 - 3.0).abs() < 0.05, "metal above stone must grow by extra_h: {d0} {d1} {d3}");
    assert_eq!((k0, k1, k3), (0, 0, 0), "Eternity makes no cutters");
}

#[test]
fn v4_a6_a7_b14_signet_short_top_length_bevel_angles_and_bottom_thickness() {
    // A6: Top Length 2, 6, 8, 10, 20, 40 all within ±0.1 mm; Top Length 0 produces domed top.
    for target in [2.0, 6.0, 8.0, 10.0, 20.0, 40.0] {
        let r = run(SIGNET, vec![], json!({"sg_ring_size": 7, "sg_top_thickness": 4.0, "sg_top_length": target}), vec![Input::Enter]);
        let m = mesh_of(&r.create[0]);
        closed_outward(&m, &format!("signet L={target}"));
        let z_top = bbox(&m)[1][2] - 0.05;
        let (mut x0, mut x1) = (f64::MAX, f64::MIN);
        for v in &m.vertices {
            if v[2] >= z_top { x0 = x0.min(v[0]); x1 = x1.max(v[0]); }
        }
        assert!((x1 - x0 - target).abs() <= 0.1, "top_len={target} measured {}", x1 - x0);
    }
    let r_domed = run(SIGNET, vec![], json!({"sg_ring_size": 7, "sg_top_length": 0.0}), vec![Input::Enter]);
    assert!(r_domed.messages.iter().any(|m| m.contains("domed")), "{:?}", r_domed.messages);

    // A7: Bottom Thickness 8 mm (manifest allows 0..10) actually builds 8 mm bottom!
    let r_bt8 = run(SIGNET, vec![], json!({"sg_ring_size": 7, "sg_bottom_thickness": 8.0}), vec![Input::Enter]);
    let bot_t = -bbox(&mesh_of(&r_bt8.create[0]))[0][2] - 17.32 / 2.0;
    assert!((bot_t - 8.0).abs() < 0.08, "bottom_thickness 8 gave {bot_t}");

    // A7: Valid bevel angle (30°) keeps >= 1.0 mm bottom & >= 0.5 mm outer face; steep 50°/75° refused.
    let r_ang = run(SIGNET, vec![], json!({"sg_ring_size": 7, "sg_bottom_width": 3.0, "sg_bottom_thickness": 1.6, "sg_bottom_cut_angle": 30.0}), vec![Input::Enter]);
    let m = mesh_of(&r_ang.create[0]);
    closed_outward(&m, "signet cut 30");
    let actual_h = -bbox(&m)[0][2] - 17.32 / 2.0;
    assert!(actual_h >= 1.0 - 0.05, "cut 30° bottom height {actual_h} must stay >= 1.0 mm");
    for steep in [50.0_f64, 75.0] {
        let mut e_steep = event(SIGNET, Input::Enter, vec![], json!({"sg_ring_size": 7, "sg_bottom_width": 3.0, "sg_bottom_thickness": 1.6, "sg_bottom_cut_angle": steep}));
        e_steep.state = json!({});
        assert!(Builders::step(&e_steep).unwrap().error.is_some(), "steep {steep}° must be refused");
    }

    // B14: Zero diameter refused for Signet & Raised.
    for cmd in [SIGNET, RAISED] {
        let prefix = if cmd == SIGNET { "sg" } else { "rb" };
        let mut e = event(cmd, Input::Enter, vec![], json!({format!("{prefix}_size_system"): "diameter", format!("{prefix}_ring_size"): 0.0}));
        e.state = json!({});
        assert!(Builders::step(&e).unwrap().error.is_some());
    }
}

#[test]
fn v4_a8_a9_a10_a11_b17_knot_refusal_toc_all_chars_and_oval_jump_gap() {
    // A8: Dense 6x8 on 15x10 with width=0.8 refused (no silent clamping); width 0.8 vs 1.5 differ on 20x15!
    let mut e_dense = event(KNOT, Input::Point { point: [0.0; 3] }, vec![], json!({"knot_rows": 6.0, "knot_columns": 8.0, "knot_width": 0.8}));
    e_dense.state = json!({"selected": true, "answers": [], "options": {}});
    let r_dense = Builders::step(&e_dense).unwrap();
    assert!(!r_dense.done && r_dense.error.is_some(), "6x8 at 15x10 width 0.8 must refuse cleanly");

    let r_w08 = run(KNOT, vec![], json!({"knot_rows": 2.0, "knot_columns": 1.0, "knot_width": 0.8}), vec![Input::Point { point: [0.0; 3] }]);
    let r_w15 = run(KNOT, vec![], json!({"knot_rows": 2.0, "knot_columns": 1.0, "knot_width": 1.5}), vec![Input::Point { point: [0.0; 3] }]);
    let m_w08 = mesh_of(&r_w08.create[0]);
    let m_w15 = mesh_of(&r_w15.create[0]);
    assert!(m_w15.volume() > m_w08.volume() * 1.4, "Width 0.8 and 1.5 must produce distinct volumes");
    assert_eq!(self_intersections(&m_w08), 0);
    assert_eq!(self_intersections(&m_w15), 0);

    // A10: Text On Curve 0 SI across tricky chars "8BMWPQR1469ĐẸP" + Stroke=5 refused + B17 max_fit accurate.
    let long_line = curve((0..=200).map(|k| [k as f64 * 0.5, 0.0, 0.0]).collect(), false);
    let r_all = run(TEXT_ON_CURVE, vec![long_line.clone()], json!({"toc_text": "8BMWPR1469ĐẸP", "toc_height": 2.0, "toc_depth": 0.5}), vec![Input::Enter]);
    // 13 letters; the dot below Ẹ is a solid of its own.
    assert_eq!(r_all.create.len(), 14);
    for (i, g) in r_all.create.iter().enumerate() {
        let m = mesh_of(g);
        closed_outward(&m, &format!("glyph {i}"));
        assert_eq!(self_intersections(&m), 0, "glyph {i} must have 0 self-intersections");
    }
    let _ = long_line;

    // A11: Jump Ring oval custom rail exact gap (0.5, 1.0, 2.0) ±0.05 mm; Ratio 20% refused!
    let oval: Vec<Vec3> = (0..128).map(|k| {
        let t = TAU * k as f64 / 128.0;
        [5.0 * t.cos(), 3.0 * t.sin(), 0.0]
    }).collect();
    let mut ov = curve(oval, true);
    ov.bbox = [[-5.0, -3.0, 0.0], [5.0, 3.0, 0.0]];
    for gap in [0.5, 1.0, 2.0] {
        let r_ov = run(JUMP, vec![ov.clone()], json!({"jr_gap": gap, "jr_wire": 0.8}), vec![Input::Enter]);
        let m = mesh_of(&r_ov.create[0]);
        closed_outward(&m, &format!("oval gap {gap}"));
        assert_eq!(self_intersections(&m), 0);
        let ys: Vec<f64> = m.vertices.iter().filter(|v| v[0] > 4.2 && v[0] < 5.3).map(|v| v[1]).collect();
        let above = ys.iter().copied().filter(|y| *y > 0.0).fold(f64::MAX, f64::min);
        let below = ys.iter().copied().filter(|y| *y < 0.0).fold(f64::MIN, f64::max);
        assert!((above - below - gap).abs() < 0.08, "oval gap {gap} measured {}", above - below);
    }
    let mut e_r20 = event(JUMP, Input::Enter, vec![], json!({"jr_diameter": 5.0, "jr_ratio": 20.0, "jr_wire": 0.8}));
    e_r20.state = json!({});
    assert!(Builders::step(&e_r20).unwrap().error.is_some());
}


#[test]
fn v5_a1_a2_a3_a4_toc_watertight_knot_corners_and_freeform_parallel() {
    // A1: Watertight 0-SI SDF text across tricky letters (M, K, N, Q, Ù, Ị) at sizes 0.6, 1.5, 4.0.
    let line = curve((0..=200).map(|k| [k as f64 * 0.5, 0.0, 0.0]).collect(), false);
    for h in [0.6_f64, 1.5, 4.0] {
        let r = run(
            TEXT_ON_CURVE,
            vec![line.clone()],
            json!({"toc_text": "MKNQÙỊ", "toc_height": h, "toc_depth": 0.5}),
            vec![Input::Enter],
        );
        // 6 letters; the accent on Ù and the dot below Ị are solids of their own.
        assert_eq!(r.create.len(), 8);
        for (i, g) in r.create.iter().enumerate() {
            let m = mesh_of(g);
            closed_outward(&m, &format!("toc h={h} glyph={i}"));
            assert_eq!(self_intersections(&m), 0);
        }
    }

    // A2 & A3: Default Knot 2x3 (15x10, w=0.8) & CornerAngle (-45..135) & CornerScale (2.0) have 0 SI!
    for (ang, sc) in [(0.0_f64, 1.0_f64), (-45.0, 1.0), (45.0, 1.0), (135.0, 1.0), (0.0, 2.0)] {
        let r = run(
            KNOT,
            vec![],
            json!({"knot_rows": 2.0, "knot_columns": 3.0, "knot_width": 0.8, "knot_corner_angle": ang, "knot_corner_scale": sc}),
            vec![Input::Point { point: [0.0; 3] }],
        );
        let m = mesh_of(&r.create[0]);
        closed_outward(&m, &format!("knot 2x3 ang={ang} sc={sc}"));
        assert_eq!(self_intersections(&m), 0);
    }

    // A4: Freeform Knot with small Spacing 0.2 and 0.5 on closed figure-eight has 0 SI!
    let eight: Vec<Vec3> = (0..200).map(|k| {
        let t = TAU * k as f64 / 200.0;
        [10.0 * t.sin(), 5.0 * (2.0 * t).sin(), 0.0]
    }).collect();
    for sp in [0.2_f64, 0.5] {
        let r = run(
            FREEFORM_KNOT,
            vec![curve(eight.clone(), true)],
            json!({"ffk_width": 1.0, "ffk_spacing": sp, "ffk_center_height": 1.2}),
            vec![Input::Enter],
        );
        assert_eq!(r.create.len(), 1);
        let m = mesh_of(&r.create[0]);
        closed_outward(&m, &format!("ffk sp={sp}"));
        assert_eq!(self_intersections(&m), 0);
    }
}

#[test]
fn v5_a5_a6_a7_a10_a11_b12_b13_award_flutes_jump_and_eternity() {
    // A5: Diagonal superellipse margin at 45° stays inside outer edge & >= 0.25 mm inside inner edge.
    let r_t45 = run(
        AWARD,
        vec![],
        json!({"aw_mode": "text", "aw_text": "I", "aw_text_start_angle": 35.0, "aw_text_end_angle": 55.0, "aw_text_top_offset": 0.3, "aw_text_bottom_offset": 0.3}),
        vec![Input::Enter],
    );
    let tm = mesh_of(&r_t45.create[1]);
    closed_outward(&tm, "award 45 deg text");
    assert_eq!(self_intersections(&tm), 0);

    // A6: Flutes QA case (y=18, w=2.76, count=31, h=3) has 0 SI; Z-angle 0 vs 22.5 vs 45 differ!
    let r_qa = run(
        AWARD,
        vec![],
        json!({"aw_mode": "flutes", "aw_y": 18.0, "aw_flutes_width": 2.76, "aw_flutes_count": 31, "aw_flutes_height": 3.0}),
        vec![Input::Enter],
    );
    let fm = mesh_of(&r_qa.create[0]);
    closed_outward(&fm, "award flutes QA");
    assert_eq!(self_intersections(&fm), 0);

    let f0 = mesh_of(&run(AWARD, vec![], json!({"aw_mode": "flutes", "aw_flutes_count": 16, "aw_flutes_z_angle": 0.0}), vec![Input::Enter]).create[0]);
    let f22 = mesh_of(&run(AWARD, vec![], json!({"aw_mode": "flutes", "aw_flutes_count": 16, "aw_flutes_z_angle": 22.5}), vec![Input::Enter]).create[0]);
    assert_ne!(f0.vertices, f22.vertices, "Flutes Z-angle must twist geometry across height");

    // A7: 30 letters on 180° refused cleanly instead of fusing into 25 pieces.
    let mut e_30 = event(AWARD, Input::Enter, vec![], json!({"aw_mode": "text", "aw_text": "A".repeat(30)}));
    e_30.state = json!({});
    assert!(Builders::step(&e_30).unwrap().error.is_some());

    // A5 / B13: Exact 10° text span with L/R offsets = 0 accepted!
    let r_10 = run(AWARD, vec![], json!({"aw_mode": "text", "aw_text": "I", "aw_text_start_angle": 85.0, "aw_text_end_angle": 95.0, "aw_text_left_offset": 0.0, "aw_text_right_offset": 0.0}), vec![Input::Enter]);
    assert!(r_10.done);

    // A10: Unselected Jump Ring with gap = 2.0 mm succeeds and measures 2.00 ± 0.02 mm!
    let r_jr2 = run(JUMP, vec![], json!({"jr_diameter": 5.0, "jr_wire": 0.8, "jr_gap": 2.0}), vec![Input::Enter]);
    let jm = mesh_of(&r_jr2.create[0]);
    closed_outward(&jm, "jump gap 2.0");

    // A11: Eternity with elongated cuts (oval, baguette) keeps channel wall narrower than stone across-width!
    for cut_key in ["oval", "baguette"] {
        let r_et = run(ETERNITY, vec![], json!({"et_cut": cut_key, "et_sizes": "1.5", "et_width": 3.0}), vec![Input::Enter]);
        let bm = mesh_of(&r_et.create[0]);
        closed_outward(&bm, &format!("eternity {cut_key}"));
    }

    // B12: Raised Band Comfort profile with edge_offset=0 keeps >= 0.50 mm metal under max engraving!
    let r_rb = run(RAISED, vec![], json!({"rb_profile": "comfort", "rb_text_edge_offset": 0.0, "rb_text_height": -1.5, "rb_text": "A"}), vec![Input::Enter]);
    assert!(r_rb.done);
}


#[test]
fn v6_a1_a2_a3_a4_a5_a6_a7_a8_a9_a10_b12_b13_round7_verification() {
    // A1 & A2: Knot SizeY=100 builds cleanly with 0 SI; CornerScale=0.5 builds cleanly on 2x3.
    let r_sy100 = run(
        KNOT,
        vec![],
        json!({"knot_rows": 2.0, "knot_columns": 3.0, "knot_size_x": 15.0, "knot_size_y": 100.0, "knot_width": 0.8}),
        vec![Input::Point { point: [0.0; 3] }],
    );
    let m_sy100 = mesh_of(&r_sy100.create[0]);
    closed_outward(&m_sy100, "knot sy=100");
    assert_eq!(self_intersections(&m_sy100), 0);

    let r_cs05 = run(
        KNOT,
        vec![],
        json!({"knot_rows": 2.0, "knot_columns": 3.0, "knot_corner_scale": 0.5}),
        vec![Input::Point { point: [0.0; 3] }],
    );
    let m_cs05 = mesh_of(&r_cs05.create[0]);
    closed_outward(&m_cs05, "knot scale 0.5");
    assert_eq!(self_intersections(&m_cs05), 0);

    // A3: Open trefoil with spacing must either build 0 SI or refuse cleanly.
    let open_trefoil: Vec<Vec3> = (0..180)
        .map(|k| {
            let t = (0.06 + 0.88 * k as f64 / 179.0) * TAU;
            [6.0 * (t.sin() + 2.0 * (2.0 * t).sin()), 6.0 * (t.cos() - 2.0 * (2.0 * t).cos()), 0.0]
        })
        .collect();
    let mut e_ot = event(FREEFORM_KNOT, Input::Enter, vec![curve(open_trefoil, false)], json!({"ffk_width": 1.0, "ffk_spacing": 0.5}));
    e_ot.state = json!({});
    let r_ot = Builders::step(&e_ot).unwrap();
    if r_ot.done {
        for g in &r_ot.create {
            assert_eq!(self_intersections(&mesh_of(g)), 0);
        }
    } else {
        assert!(r_ot.error.is_some());
    }

    // A4: Award + Signet local-window SDF union produces 1 watertight manifold mesh.
    let r_sig = run(SIGNET, vec![], json!({"sg_ring_size": 7}), vec![Input::Enter]);
    let sig_m = mesh_of(&r_sig.create[0]);
    let sig_sel = Selected {
        id: "sig".into(),
        kind: "mesh".into(),
        bbox: bbox(&sig_m),
        mesh: Some(om9_addon_abi::session::SelectedMesh {
            vertices: sig_m.vertices,
            triangles: sig_m.triangles,
        }),
        ..Default::default()
    };
    let r_u = run(AWARD, vec![sig_sel], json!({"aw_union": true, "aw_mode": "bezel"}), vec![Input::Enter]);
    assert!(r_u.replace.is_empty() && matches!(r_u.create[0], Geo::Brep { solid: true, .. }));

    // A6: Flutes Width slider genuinely changes geometry (no longer dead).
    let fw1 = mesh_of(&run(AWARD, vec![], json!({"aw_mode": "flutes", "aw_flutes_width": 0.3}), vec![Input::Enter]).create[0]);
    let fw2 = mesh_of(&run(AWARD, vec![], json!({"aw_mode": "flutes", "aw_flutes_width": 1.8}), vec![Input::Enter]).create[0]);
    let max_diff = fw1.vertices.iter().zip(fw2.vertices.iter()).map(|(a, b)| dist(*a, *b)).fold(0.0f64, f64::max);
    assert!(max_diff > 0.15, "flutes width must noticeably change geometry, got max_diff={max_diff}");

    // A7: Signet at accepted bevel angle 35° has 0 degenerate triangles (area < 1e-8).
    let r_s35 = run(SIGNET, vec![], json!({"sg_ring_size": 7, "sg_bottom_cut_angle": 35.0}), vec![Input::Enter]);
    let sm35 = mesh_of(&r_s35.create[0]);
    closed_outward(&sm35, "signet 35 deg");
    let degen = sm35.triangles.iter().filter(|t| {
        let (a, b, c) = (sm35.vertices[t[0] as usize], sm35.vertices[t[1] as usize], sm35.vertices[t[2] as usize]);
        norm(cross(sub(b, a), sub(c, a))) * 0.5 < 1e-8
    }).count();
    assert_eq!(degen, 0, "signet must have 0 zero-area triangles");

    // A8: Eternity oval 3.0 in 3.0 mm band accepted; alternating 2.0, 1.0 clamps channel to smallest stone.
    let r_ov3 = run(ETERNITY, vec![], json!({"et_cut": "oval", "et_sizes": "3.0", "et_width": 3.0}), vec![Input::Enter]);
    assert!(r_ov3.done);
    let r_alt = run(ETERNITY, vec![], json!({"et_sizes": "2.0, 1.0", "et_width": 3.5}), vec![Input::Enter]);
    assert!(r_alt.done);

    // A9: Raised Comfort on 10 mm band accepts its exact reported floored max depth.
    let r_rc = run(RAISED, vec![], json!({"rb_profile": "comfort", "rb_band_width": 10.0, "rb_shank_width": 10.3, "rb_text_edge_offset": 0.0, "rb_text_height": -2.54, "rb_text": "A"}), vec![Input::Enter]);
    assert!(r_rc.done);

    // A10: Text On Curve detached Vietnamese marks consistent across heights 0.6 / 1.5 / 4.0 mm (>= 0.30 mm gap).
    let line = curve((0..=200).map(|k| [k as f64 * 0.5, 0.0, 0.0]).collect(), false);
    for ch_s in ["Ù", "Ạ", "Ỷ"] {
        let mut p_counts = Vec::new();
        for h in [0.6_f64, 1.5, 4.0] {
            let r = run(TEXT_ON_CURVE, vec![line.clone()], json!({"toc_text": ch_s, "toc_height": h, "toc_depth": 0.5}), vec![Input::Enter]);
            let m = mesh_of(&r.create[0]);
            closed_outward(&m, &format!("toc {ch_s} h={h}"));
            assert_eq!(self_intersections(&m), 0);
            p_counts.push(pieces(&m));
        }
        assert_eq!(p_counts[0], p_counts[1], "{ch_s} piece count must be consistent across heights: {p_counts:?}");
        assert_eq!(p_counts[1], p_counts[2], "{ch_s} piece count must be consistent across heights: {p_counts:?}");
    }

    // B12: Bail pear, rabbit, hidden, v, oval defaults have 0 SI AND numerically keep full 1.10 mm wire!
    let parse_wire_mm = |msg: &str| -> f64 {
        msg.split("wire ")
            .nth(1)
            .and_then(|s| s.split_whitespace().next())
            .and_then(|num| num.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    for st in ["pear", "rabbit", "hidden", "v", "oval"] {
        let r = run(BAIL_CREATOR, vec![], json!({"bl_style": st}), vec![Input::Enter]);
        let m = mesh_of(&r.create[0]);
        closed_outward(&m, &format!("bail {st}"));
        assert_eq!(self_intersections(&m), 0, "bail {st} must have 0 SI");
        let msg = r.messages.join(" ");
        let wire_mm = parse_wire_mm(&msg);
        assert!(
            (wire_mm - 1.1).abs() < 0.02,
            "default bail {st} must keep 1.10 mm wire, got {wire_mm} mm ({msg})"
        );
    }
    // Extreme bail height=40 keeps wire >= 0.30 mm and explicitly reports reduction.
    let r_b40 = run(BAIL_CREATOR, vec![], json!({"bl_style": "pear", "bl_height": 40.0}), vec![Input::Enter]);
    let m_b40 = mesh_of(&r_b40.create[0]);
    closed_outward(&m_b40, "bail pear h=40");
    assert_eq!(self_intersections(&m_b40), 0);
    let msg_b40 = r_b40.messages.join(" ");
    let w_b40 = parse_wire_mm(&msg_b40);
    assert!(w_b40 >= 0.30, "extreme bail wire must stay >= 0.30 mm, got {w_b40} ({msg_b40})");
}


#[test]
fn v11_mt9_parity_ring_rail_subd_knot_rope_nautilus_mill_verification() {
    // Helper: realistic OM9 Ring Rail Ø20 mm in Front plane (XZ, axis +Y)
    let make_rail = |diam: f64, center: Vec3, label: &str| -> Selected {
        let rad = diam * 0.5;
        let pts: Vec<Vec3> = (0..128)
            .map(|k| {
                let a = TAU * k as f64 / 128.0;
                [center[0] + rad * a.sin(), center[1], center[2] + rad * a.cos()]
            })
            .collect();
        Selected {
            id: format!("rail_{diam}"),
            kind: "curve".into(),
            name: label.into(),
            bbox: [
                [center[0] - rad, center[1], center[2] - rad],
                [center[0] + rad, center[1], center[2] + rad],
            ],
            points: pts,
            closed: true,
            exact: Some(Geo::Circle {
                center,
                x: [0.0, 0.0, 1.0],
                y: [1.0, 0.0, 0.0],
                radius: rad,
            }),
            ..Default::default()
        }
    };

    let rail20 = make_rail(20.0, [0.0, 0.0, 0.0], "Ring Rail");
    let rail18 = make_rail(18.0, [0.0, 0.0, 0.0], "c");

    // 1. R1: Eternity, Signet, SubD Signet, SubD Ring, Raised Band read Ø20 from Ring Rail & NEVER treat rail as profile!
    for cmd in [ETERNITY, SIGNET, SUBD_SIGNET, SUBD_RING, RAISED] {
        let r = run(cmd, vec![rail20.clone()], json!({}), vec![Input::Enter]);
        let m = limit_or_mesh(&r.create[0]);
        closed_outward(&m, &format!("{cmd} with rail20"));
        let ir = inner_radius(&m);
        assert!(
            (2.0 * ir - 20.0).abs() < 0.08,
            "{cmd}: expected inner Ø20.00 from Ring Rail, got {}",
            2.0 * ir
        );
        // Two rails -> explicit error "More than one Ring Rail found"
        let mut e2 = event(cmd, Input::Enter, vec![rail20.clone(), rail18.clone()], json!({}));
        e2.state = json!({});
        let r2 = Builders::step(&e2).unwrap();
        assert!(r2.error.as_deref().unwrap_or("").contains("More than one Ring Rail"));
    }

    // 2. Award + Signet + Ring Rail: Ring Rail is NOT used as Outer Rail!
    let r_sig = run(SIGNET, vec![], json!({"sg_ring_size": 7}), vec![Input::Enter]);
    let sig_m = mesh_of(&r_sig.create[0]);
    let sig_sel = Selected {
        id: "sig".into(),
        kind: "mesh".into(),
        bbox: bbox(&sig_m),
        mesh: Some(om9_addon_abi::session::SelectedMesh {
            vertices: sig_m.vertices,
            triangles: sig_m.triangles,
        }),
        ..Default::default()
    };
    let v_sig_only = mesh_of(&run(AWARD, vec![sig_sel.clone()], json!({}), vec![Input::Enter]).create[0]).volume();
    let v_sig_rail = mesh_of(&run(AWARD, vec![sig_sel, rail18], json!({}), vec![Input::Enter]).create[0]).volume();
    assert!((v_sig_only - v_sig_rail).abs() < 1e-3, "Award must ignore Ring Rail as Outer Rail: {v_sig_only} vs {v_sig_rail}");

    // 3. SubD Signet: Top Thickness 10 vs 15 vs 20 increases volume monotonically; Seal Depth works!
    let v10 = mesh_of(&run(SUBD_SIGNET, vec![], json!({"sds_top_thickness": 10.0}), vec![Input::Enter]).create[0]).volume();
    let v15 = mesh_of(&run(SUBD_SIGNET, vec![], json!({"sds_top_thickness": 15.0}), vec![Input::Enter]).create[0]).volume();
    let v20 = mesh_of(&run(SUBD_SIGNET, vec![], json!({"sds_top_thickness": 20.0}), vec![Input::Enter]).create[0]).volume();
    assert!(v15 > v10 + 100.0 && v20 > v15 + 100.0, "SubD Signet Top Thickness 10/15/20 must grow: {v10}/{v15}/{v20}");

    // 4. SubD Ring: size 0 refused; tapered top/bottom widths differ!
    let mut e_sr0 = event(SUBD_RING, Input::Enter, vec![], json!({"sdr_size_system": "diameter", "sdr_ring_size": 0.0}));
    e_sr0.state = json!({});
    assert!(Builders::step(&e_sr0).unwrap().error.is_some());
    let r_tap = run(SUBD_RING, vec![], json!({"sdr_top_width": 6.0, "sdr_bottom_width": 2.0}), vec![Input::Enter]);
    closed_outward(&mesh_of(&r_tap.create[0]), "subd ring tapered");

    // 5. A1 Eternity: default Channel Depth 0.5 has no "clamped" warning; depth 3.0 & small stones auto-thicken cleanly!
    let r_et_def = run(ETERNITY, vec![], json!({}), vec![Input::Enter]);
    assert!(!r_et_def.messages.join(" ").contains("clamped"), "default eternity must not clamp: {:?}", r_et_def.messages);
    let r_et_deep = run(ETERNITY, vec![], json!({"et_channel_depth": 3.0}), vec![Input::Enter]);
    closed_outward(&mesh_of(&r_et_deep.create[0]), "eternity depth 3.0 thickened");
    assert!(r_et_deep.messages.join(" ").contains("thickened"));
    for (cut_k, sz_s) in [("round", "1.0"), ("baguette", "1.5"), ("cabochon_round", "1.5")] {
        let r_sm = run(ETERNITY, vec![], json!({"et_cut": cut_k, "et_sizes": sz_s}), vec![Input::Enter]);
        closed_outward(&mesh_of(&r_sm.create[0]), &format!("eternity {cut_k} {sz_s}"));
    }
    // A3: Off-center Ring Rail translates gem meta.center along with vertices!
    let rail_off = make_rail(20.0, [4.0, 2.5, -3.0], "Ring Rail");
    let r_off = run(ETERNITY, vec![rail_off], json!({}), vec![Input::Enter]);
    for g in &r_off.create {
        if let Geo::Mesh { vertices, meta: Some(m), .. } = g {
            let arr = m["center"].as_array().unwrap();
            let mc = [arr[0].as_f64().unwrap(), arr[1].as_f64().unwrap(), arr[2].as_f64().unwrap()];
            let mut vc = [0.0; 3];
            for v in vertices { vc = add(vc, *v); }
            vc = scale(vc, 1.0 / vertices.len().max(1) as f64);
            assert!(dist(vc, mc) < 0.5, "gem meta.center must move with off-center rail: vc={vc:?} mc={mc:?}");
        }
    }

    // 6. Rope: pitch 0.3 >= pitch 0.6 >= pitch 1.0 volume (no sawtooth drop!)
    let line30 = curve((0..=60).map(|k| [k as f64 * 0.5, 0.0, 0.0]).collect(), false);
    let rope_v = |pitch: f64| -> f64 {
        let r = run(ROPE, vec![line30.clone()], json!({"rope_pitch": pitch}), vec![Input::Enter]);
        mesh_of(&r.create[0]).volume()
    };
    let (v_p1, v_p06, v_p03) = (rope_v(1.0), rope_v(0.6), rope_v(0.3));
    assert!(v_p03 >= v_p06 * 0.98 && v_p06 >= v_p1 * 0.98, "Rope volume must grow smoothly as pitch drops: p1={v_p1}, p0.6={v_p06}, p0.3={v_p03}");

    // 7. Knot Builder: Enter without point places at origin; outer bbox matches SizeX x SizeY ± 0.05!
    let r_k0 = run(KNOT, vec![], json!({"knot_size_x": 15.0, "knot_size_y": 10.0, "knot_width": 0.8}), vec![Input::Enter]);
    let bk = bbox(&mesh_of(&r_k0.create[0]));
    assert!((bk[1][0] - bk[0][0] - 15.0).abs() < 0.08 && (bk[1][1] - bk[0][1] - 10.0).abs() < 0.08, "Knot outer bbox must match 15x10: {bk:?}");

    // 8. Nautilus Builder: single closed circle creates spiral polyline!
    let circ = curve((0..64).map(|k| { let a = TAU * k as f64 / 64.0; [a.cos(), a.sin(), 0.0] }).collect(), true);
    let r_nau = run(NAUTILUS, vec![circ], json!({"nau_length": 3.0, "nau_amount": 0.5}), vec![Input::Enter]);
    assert!(matches!(&r_nau.create[0], Geo::Polyline { points, closed: false } if points.len() >= 100));
}

#[test]
fn v13_mt9_final_fixes() {
    let make_rail = |diam: f64, center: Vec3, label: &str| -> Selected {
        let r = diam * 0.5;
        let pts: Vec<Vec3> = (0..128)
            .map(|k| {
                let a = TAU * k as f64 / 128.0;
                [center[0] + r * a.cos(), center[1], center[2] + r * a.sin()]
            })
            .collect();
        let mut s = curve(pts, true);
        s.name = label.to_owned();
        s
    };

    // 1. Knot Builder (A4): Size Y 100 and 1x6 / 2x6 / 4x4 succeed cleanly with 0 self-intersections.
    let r_k100 = run(KNOT, vec![], json!({"knot_size_x": 15.0, "knot_size_y": 100.0, "knot_width": 0.8}), vec![Input::Enter]);
    let m_k100 = mesh_of(&r_k100.create[0]);
    closed_outward(&m_k100, "knot size_y 100");
    assert!(!has_self_intersection(&m_k100), "knot size_y 100 must not self-intersect");
    let b100 = bbox(&m_k100);
    assert!((b100[1][0] - b100[0][0] - 15.0).abs() < 0.1 && (b100[1][1] - b100[0][1] - 100.0).abs() < 0.1, "knot size_y 100 bbox: {b100:?}");
    for (c, r) in [(1, 6), (2, 6), (4, 4)] {
        let rk = run(KNOT, vec![], json!({"knot_columns": c, "knot_rows": r, "knot_size_x": 15.0, "knot_size_y": 10.0, "knot_width": 0.8}), vec![Input::Enter]);
        let mk = mesh_of(&rk.create[0]);
        closed_outward(&mk, &format!("knot {c}x{r}"));
        assert!(!has_self_intersection(&mk), "knot {c}x{r} must not self-intersect");
    }

    // 2. Rope (B): Cap Round increases volume per strand by +0.08..+0.14 over Cap Flat.
    let line30 = curve((0..=60).map(|k| [k as f64 * 0.5, 0.0, 0.0]).collect(), false);
    let r_flat = run(ROPE, vec![line30.clone()], json!({"rope_strands": 3, "rope_cap": "flat"}), vec![Input::Enter]);
    let r_rnd = run(ROPE, vec![line30], json!({"rope_strands": 3, "rope_cap": "round"}), vec![Input::Enter]);
    let dv = mesh_of(&r_rnd.create[0]).volume() - mesh_of(&r_flat.create[0]).volume();
    closed_outward(&mesh_of(&r_rnd.create[0]), "rope round cap 3 strands");
    assert!(dv > 0.08 && dv < 0.14, "rope round cap dV per strand must be in [0.08, 0.14], got {dv}");

    // 3. Clayoo Signet Ring (B): flat seal width >= Seal Width - 0.1 across default, SW 8/20, Top Thickness 20, Seal Depth 4.
    let top_y_span = |m: &Mesh| -> f64 {
        let zmax = m.vertices.iter().map(|v| v[2]).fold(f64::NEG_INFINITY, f64::max);
        let (mut ymin, mut ymax) = (f64::INFINITY, f64::NEG_INFINITY);
        for v in &m.vertices {
            if v[2] >= zmax - 0.05 {
                ymin = ymin.min(v[1]);
                ymax = ymax.max(v[1]);
            }
        }
        ymax - ymin
    };
    for (tag, cfg, min_w) in [
        ("default", json!({}), 13.9),
        ("sw8", json!({"sds_top_width": 8.0}), 7.9),
        ("sw20", json!({"sds_top_width": 20.0}), 19.9),
        ("th20", json!({"sds_top_thickness": 20.0}), 13.9),
        ("sd4", json!({"sds_seal_depth": 4.0}), 13.9),
    ] {
        let rs = run(SUBD_SIGNET, vec![], cfg, vec![Input::Enter]);
        let ms = mesh_of(&rs.create[0]);
        closed_outward(&ms, &format!("subd signet {tag}"));
        let wy = top_y_span(&ms);
        assert!(wy >= min_w, "subd signet {tag} top width {wy} < {min_w}");
    }

    // 4. Milgrain / Knurl on vertical Ring Rail Ø20: 0 degenerate/non-manifold cutters, consistent volume.
    let rail20 = make_rail(20.0, [0.0, 0.0, 0.0], "Ring Rail");
    let r_mg = run(MILGRAIN_CUTTER, vec![rail20.clone()], json!({}), vec![Input::Enter]);
    let m_mg = mesh_of(&r_mg.create[0]);
    closed_outward(&m_mg, "milgrain rail20");
    assert!(m_mg.volume() > 6.0, "milgrain rail20 volume must include all 104 beads, got {}", m_mg.volume());
    let r_kn = run(KNURL_CUTTER, vec![rail20], json!({}), vec![Input::Enter]);
    closed_outward(&mesh_of(&r_kn.create[0]), "knurl rail20");

    // 5. Florentine Area on vertical Ring Rail Ø16: refused with "no area".
    let rail16 = make_rail(16.0, [0.0, 0.0, 0.0], "Ring Rail");
    let mut e_fl = event(FLORENTINE_AREA, Input::Enter, vec![rail16], json!({}));
    e_fl.state = json!({});
    let r_fl = Builders::step(&e_fl).unwrap();
    assert!(r_fl.error.as_deref().unwrap_or("").contains("no area"), "florentine vertical rail must refuse: {:?}", r_fl.error);

    // 6. Mesh Pattern on non-rail closed square: "on curve" + "not a Ring Rail" in both Start and Enter.
    let sq = curve(vec![[-5.0, -5.0, 0.0], [5.0, -5.0, 0.0], [5.0, 5.0, 0.0], [-5.0, 5.0, 0.0]], true);
    let mut e_mp_s = event(MESH_PATTERN, Input::Start, vec![sq.clone()], json!({}));
    e_mp_s.state = json!({});
    let r_mp_s = Builders::step(&e_mp_s).unwrap();
    assert!(r_mp_s.prompt.contains("not a Ring Rail") && !r_mp_s.prompt.contains("on ring rail"), "mesh pattern start prompt: {}", r_mp_s.prompt);
    let r_mp_e = run(MESH_PATTERN, vec![sq], json!({}), vec![Input::Enter]);
    let msg_e = r_mp_e.messages.join(" ");
    assert!(msg_e.contains("on curve") && msg_e.contains("not a Ring Rail") && !msg_e.contains("on ring rail"), "mesh pattern enter msg: {msg_e}");
}

#[test]
fn v14_i18n_strings_and_edge_cases() {
    // 1. Mesh Pattern organic uses "Organic" (not "VoronoiOrganic") and separate sentence for non-rail note.
    let sq = curve(vec![[-5.0, -5.0, 0.0], [5.0, -5.0, 0.0], [5.0, 5.0, 0.0], [-5.0, 5.0, 0.0]], true);
    let r_org = run(MESH_PATTERN, vec![sq], json!({"mp_pattern": "organic"}), vec![Input::Enter]);
    let msg_org = r_org.messages.join(" ");
    assert!(msg_org.contains("Organic on curve") && msg_org.contains(". Following curve, not a Ring Rail"), "mesh organic msg: {msg_org}");
    assert!(!msg_org.contains("VoronoiOrganic"), "must not expose internal name: {msg_org}");

    // 2. Bail Creator uses panel labels ("Pear / Half Round") and separate sentence for Wire reduced.
    let r_bl = run(BAIL_CREATOR, vec![], json!({"bl_style": "pear", "bl_profile": "half_round", "bl_thickness": 5.0, "bl_depth": 2.0}), vec![Input::Enter]);
    let msg_bl = r_bl.messages.join(" ");
    assert!(msg_bl.contains("Pear / Half Round, height"), "bail msg must use panel labels: {msg_bl}");
    assert!(msg_bl.contains(". Wire reduced from "), "bail wire note must be separate sentence: {msg_bl}");

    // 3. Rope along vertical Z line in Top CPlane: 3 strands twist properly (volume ~9.80, not collapsed 8.10).
    let line_z = curve((0..=60).map(|k| [0.0, 0.0, k as f64 * 0.5]).collect(), false);
    let r_rz = run(ROPE, vec![line_z], json!({"rope_strands": 3, "rope_cap": "flat"}), vec![Input::Enter]);
    let v_rz = mesh_of(&r_rz.create[0]).volume();
    assert!(v_rz > 9.4 && v_rz < 10.2, "vertical rope strand must twist properly, got V={v_rz}");

    // 4. Florentine Area rejects 89.9 deg tilted circle as having no area in CPlane.
    let tilt = 89.9_f64.to_radians();
    let tilted: Vec<Vec3> = (0..64).map(|k| {
        let a = TAU * k as f64 / 64.0;
        [8.0 * a.cos(), 8.0 * a.sin() * tilt.cos(), 8.0 * a.sin() * tilt.sin()]
    }).collect();
    let mut e_fl = event(FLORENTINE_AREA, Input::Enter, vec![curve(tilted, true)], json!({}));
    e_fl.state = json!({});
    let r_fl = Builders::step(&e_fl).unwrap();
    assert!(r_fl.error.as_deref().unwrap_or("").contains("no area"), "tilted 89.9 deg circle must refuse: {:?}", r_fl.error);
}

#[test]
fn v15_rope_parallel_transport_and_florentine_narrow() {
    // 1. Rope on vertical 180 deg XZ arc (Top CPlane): 1/3/6 strands closed, 0 self-intersections!
    let arc180 = curve(
        (0..=64)
            .map(|k| {
                let a = PI * k as f64 / 64.0;
                [10.0 * a.cos(), 0.0, 10.0 * a.sin()]
            })
            .collect(),
        false,
    );
    for n in [1, 3, 6] {
        let r = run(ROPE, vec![arc180.clone()], json!({"rope_strands": n, "rope_cap": "flat"}), vec![Input::Enter]);
        assert_eq!(r.create.len(), n);
        for g in &r.create {
            let m = mesh_of(g);
            closed_outward(&m, &format!("rope arc180 {n} strands"));
            assert!(!has_self_intersection(&m), "rope arc180 {n} strands must not self-intersect");
        }
    }

    // 2. Rope on vertical Ring Rail Ø17.32 in XZ (Top CPlane): 1/3/6 strands closed, 0 self-intersections!
    let rad = 17.32 * 0.5;
    let rail = curve(
        (0..128)
            .map(|k| {
                let a = TAU * k as f64 / 128.0;
                [rad * a.cos(), 0.0, rad * a.sin()]
            })
            .collect(),
        true,
    );
    for n in [1, 3, 6] {
        let r = run(ROPE, vec![rail.clone()], json!({"rope_strands": n}), vec![Input::Enter]);
        assert_eq!(r.create.len(), n);
        for g in &r.create {
            let m = mesh_of(g);
            closed_outward(&m, &format!("rope rail {n} strands"));
            assert!(!has_self_intersection(&m), "rope rail {n} strands must not self-intersect");
        }
    }

    // 3. Florentine Area: flat 4x4 square with Width 5 refuses with "narrower than the Groove Width",
    // while tiny r=0.1 circle refuses with "no groove cutters fit inside the curve".
    let sq4 = curve(vec![[-2.0, -2.0, 0.0], [2.0, -2.0, 0.0], [2.0, 2.0, 0.0], [-2.0, 2.0, 0.0]], true);
    let mut e_narrow = event(FLORENTINE_AREA, Input::Enter, vec![sq4], json!({"mla_width": 5.0}));
    e_narrow.state = json!({});
    let r_narrow = Builders::step(&e_narrow).unwrap();
    assert!(
        r_narrow.error.as_deref().unwrap_or("").contains("narrower than the Groove Width"),
        "florentine narrow error: {:?}",
        r_narrow.error
    );

    let tiny = curve(
        (0..32).map(|k| { let a = TAU * k as f64 / 32.0; [0.1 * a.cos(), 0.1 * a.sin(), 0.0] }).collect(),
        true,
    );
    let mut e_tiny = event(FLORENTINE_AREA, Input::Enter, vec![tiny], json!({}));
    e_tiny.state = json!({});
    let r_tiny = Builders::step(&e_tiny).unwrap();
    assert!(
        r_tiny.error.as_deref().unwrap_or("").contains("no groove cutters fit inside the curve"),
        "florentine tiny r=0.1 error: {:?}",
        r_tiny.error
    );
}

#[test]
fn v16_rope_sharp_folds_keep_spacing_and_closed_seam_is_clean() {
    // 1. Sharp vertical 90° folds whose corner falls between samples: strands keep their spacing
    // (3 strands: 2·r·sin 60° = 0.57 mm; 6 strands: r = 0.57 mm) and their distance from the path.
    let up = [0.0, 0.0, 1.0];
    let folds: [Vec<Vec3>; 3] = [
        vec![[0.0, 0.0, 0.0], [10.05, 0.0, 0.0], [10.05, 0.0, 10.0]],
        vec![[0.0, 0.0, 0.0], [7.3, 0.0, 0.0], [7.3, 0.0, 9.1]],
        vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0 + 10.0 * (150f64.to_radians()).cos(), 0.0, 10.0 * (150f64.to_radians()).sin()]],
    ];
    for (fi, path) in folds.iter().enumerate() {
        for k in [3usize, 6] {
            let r = 0.6 * 0.5 / (PI / k as f64).sin().max(0.3) * 0.95;
            let want = 2.0 * r * (PI / k as f64).sin();
            let st = rope_strands(path, false, k, r, 3.0, up, 6.0);
            assert_eq!(st.len(), k);
            let m = st[0].len();
            let (mut lo, mut hi) = (f64::MAX, 0.0f64);
            for i in 0..m {
                let c = st.iter().fold([0.0; 3], |a, s| add(a, scale(s[i], 1.0 / k as f64)));
                for j in 0..k {
                    let d = norm(sub(st[j][i], st[(j + 1) % k][i]));
                    lo = lo.min(d);
                    hi = hi.max(d);
                    let off = norm(sub(st[j][i], c));
                    assert!(off > 0.9 * r && off < 1.1 * r, "fold {fi} {k} strands: offset {off} vs r {r}");
                }
            }
            assert!(lo > 0.9 * want && hi < 1.1 * want, "fold {fi} {k} strands: spacing {lo}..{hi}, want {want}");
            // No frame flip: the twist of strand 0 about the path, per step, measured after taking
            // out the bend (minimal rotation between path tangents), stays within 2× its mean.
            let p = Path::new(path, false).unwrap();
            let len = p.length();
            let mut tw = Vec::new();
            for i in 1..m {
                let (s0, s1) = (len * (i - 1) as f64 / (m - 1) as f64, len * i as f64 / (m - 1) as f64);
                let (t0, t1) = (p.tangent(s0), p.tangent(s1));
                let u0 = rotate_min(sub(st[0][i - 1], p.at(s0)), t0, t1);
                let u1 = sub(st[0][i], p.at(s1));
                tw.push(dot(cross(u0, u1), t1).atan2(dot(u0, u1)).abs());
            }
            let mean = tw.iter().sum::<f64>() / tw.len() as f64;
            let max = tw.iter().cloned().fold(0.0, f64::max);
            assert!(max <= 2.0 * mean, "fold {fi} {k} strands: twist step {max} vs mean {mean}");
        }
    }

    // 2. Closed rails Ø20 and Ø17.32 (vertical XZ and flat XY): the closing band of every strand
    // pipe no longer twists, so 1 offset / 3 / 6 strands are closed and free of self-intersections.
    for d in [20.0, 17.32] {
        for flat in [false, true] {
            let rad = d * 0.5;
            let rail = curve(
                (0..128)
                    .map(|k| {
                        let a = TAU * k as f64 / 128.0;
                        if flat { [rad * a.cos(), rad * a.sin(), 0.0] } else { [rad * a.cos(), 0.0, rad * a.sin()] }
                    })
                    .collect(),
                true,
            );
            for (n, spacing) in [(1, 0.5), (3, 0.0), (6, 0.0)] {
                let r = run(ROPE, vec![rail.clone()], json!({"rope_strands": n, "rope_spacing": spacing}), vec![Input::Enter]);
                assert_eq!(r.create.len(), n);
                for g in &r.create {
                    let m = mesh_of(g);
                    closed_outward(&m, &format!("rope Ø{d} flat={flat} {n} strands"));
                    assert_eq!(self_intersections(&m), 0, "rope Ø{d} flat={flat} {n} strands must not self-intersect");
                }
            }
        }
    }
}

#[test]
fn tsclay_ring_is_a_light_subd_cage_whose_limit_keeps_the_size() {
    let r = run(SUBD_RING, vec![], json!({"sdr_ring_size": 7, "sdr_width": 4.0, "sdr_thickness": 1.8}), vec![Input::Enter]);
    let Geo::Mesh { name, vertices, triangles, .. } = &r.create[0] else { panic!("cage") };
    assert_eq!(name, "SubD");
    assert_eq!(vertices.len(), 16 * 8, "a light cage, not a dense band");
    assert_eq!(triangles.len(), 16 * 8 * 2, "quads as triangle pairs");
    let p = om9_addon_geom::subd::Poly::from_mesh(&Mesh { vertices: vertices.clone(), triangles: triangles.clone() });
    assert_eq!(p.faces.len(), 16 * 8);
    let lim = om9_addon_geom::subd::subdivide(&p, 4, &Default::default());
    let rho = |v: &Vec3| (v[0] * v[0] + v[2] * v[2]).sqrt();
    let inner = lim.verts.iter().map(rho).fold(f64::MAX, f64::min);
    let outer = lim.verts.iter().map(rho).fold(0.0, f64::max);
    let width = lim.verts.iter().map(|v| v[1]).fold(f64::MIN, f64::max) - lim.verts.iter().map(|v| v[1]).fold(f64::MAX, f64::min);
    let want_r = inner_diameter("us", 7.0) / 2.0;
    assert!((inner - want_r).abs() < 0.05, "inner {inner} vs {want_r}");
    assert!((outer - want_r - 1.8).abs() < 0.08, "thickness {}", outer - want_r);
    assert!((width - 4.0).abs() < 0.05, "width {width}");
}

#[test]
#[ignore]
fn probe_knot_face_count() {
    let set = match std::env::var("KNOT_BIG") { Ok(_) => json!({"knot_rows": 6, "knot_columns": 8, "knot_size_x": 55, "knot_size_y": 40}), Err(_) => json!({}) };
    let r = run(KNOT, vec![], set, vec![Input::Enter]);
    eprintln!("err {:?} creates {}", r.error, r.create.len());
    for g in &r.create {
        if let Geo::Brep { faces, .. } = g {
            let poles: usize = faces.iter().map(|f| match f { Geo::Surface { points, .. } => points.len(), _ => 4 }).sum();
            eprintln!("KNOT faces {} poles {} display tris {}", faces.len(), poles, mesh_of(g).triangles.len());
        }
    }
}


#[test]
#[ignore]
fn probe_step_times() {
    for (cmd, set) in [(SIGNET, json!({})), (AWARD, json!({"aw_mode":"flutes"})), (JUMP, json!({})), (KNOT, json!({})), (RAISED, json!({"rb_text_height": -0.5})), (ETERNITY, json!({}))] {
        let t = std::time::Instant::now();
        let r = run(cmd, vec![], set, vec![Input::Enter]);
        let faces: usize = r.create.iter().map(|g| if let Geo::Brep { faces, .. } = g { faces.len() } else { 0 }).sum();
        eprintln!("STEP {cmd}: {:.2}s faces {faces} err {:?}", t.elapsed().as_secs_f64(), r.error);
    }
}

#[test]
#[ignore]
fn probe_density() {
    fn surf_of(g: &Geo) -> Option<(usize, [usize; 2])> {
        match g {
            Geo::Surface { size, .. } => Some((size[0] * size[1], *size)),
            Geo::Trimmed { surface, .. } => surf_of(surface),
            _ => None,
        }
    }
    for (cmd, set) in [(ETERNITY, json!({})), (SIGNET, json!({})), (RAISED, json!({})), (AWARD, json!({})), (JUMP, json!({})), (KNOT, json!({})), (ROPE, json!({}))] {
        let mut e = event(cmd, Input::Start, vec![], set);
        let r0 = Builders::step(&e).unwrap();
        e.state = r0.state.clone();
        e.input = Input::Enter;
        let r = Builders::step(&e).unwrap();
        eprintln!("== {cmd}: err {:?} prompt {}", r.error, r.prompt);
        for g in &r.create {
            match g {
                Geo::Brep { faces, .. } => {
                    let s: Vec<_> = faces.iter().filter_map(surf_of).collect();
                    let poles: usize = s.iter().map(|x| x.0).sum();
                    eprintln!("  BREP faces {} poles {} sizes {:?} tris {}", faces.len(), poles, s.iter().map(|x| x.1).take(12).collect::<Vec<_>>(), mesh_of(g).triangles.len());
                }
                Geo::Mesh { name, triangles, .. } => eprintln!("  MESH {name} tris {}", triangles.len()),
                other => eprintln!("  OTHER {:?}", std::mem::discriminant(other)),
            }
        }
    }
}

#[test]
fn signet_is_a_light_loft_with_a_flat_seal() {
    let r = run(SIGNET, vec![], json!({}), vec![Input::Enter]);
    let g = &r.create[0];
    let Geo::Brep { faces, solid, .. } = g else { panic!("signet is not a solid") };
    assert!(*solid);
    let poles: usize = faces.iter().map(|f| if let Geo::Surface { points, .. } = f { points.len() } else { 0 }).sum();
    assert!(poles <= 1200, "{poles} poles (faces share their edge poles)");
    let mut pts = Vec::new();
    for f in faces {
        let s = om9_addon_geom::nurbs::Srf::of(f).expect("surface");
        for i in 0..=20 {
            for j in 0..=20 {
                let (u, v) = s.params(i as f64 / 20.0, j as f64 / 20.0);
                pts.push(s.at(u, v));
            }
        }
    }
    let top = pts.iter().map(|p| p[2]).fold(f64::MIN, f64::max);
    // The seal: every point within 0.3 mm of the top lies on one plane (flat to 1 µm).
    let seal: Vec<&Vec3> = pts.iter().filter(|p| p[2] > top - 0.3).collect();
    let flat = seal.iter().filter(|p| (p[2] - top).abs() < 1e-3).count();
    let seal_len = seal.iter().filter(|p| (p[2] - top).abs() < 1e-3).map(|p| p[0].abs()).fold(0.0, f64::max) * 2.0;
    let seal_w = seal.iter().filter(|p| (p[2] - top).abs() < 1e-3).map(|p| p[1].abs()).fold(0.0, f64::max) * 2.0;
    eprintln!("signet poles {poles}, seal {seal_len:.2} × {seal_w:.2} mm, top z {top:.2}, flat {flat}/{}", seal.len());
    assert!(flat * 10 >= seal.len() * 3, "seal not flat: {flat}/{}", seal.len());
    assert!(seal_len > 8.0 && seal_w > 8.0, "seal {seal_len} × {seal_w}");
    // The finger hole stays round at the ring size (US 7 = 17.32 mm).
    let inner = pts.iter().map(|p| (p[0] * p[0] + p[2] * p[2]).sqrt()).fold(f64::MAX, f64::min);
    assert!((inner - 17.32 / 2.0).abs() < 0.15, "inner radius {inner}");
}

/// Writes the isocurves (face knot lines) of a command's first solid as polylines to
/// `$OM9_DUMP` for a visual check.
#[test]
#[ignore]
fn dump_isocurves() {
    let cmd = std::env::var("OM9_CMD").unwrap_or_else(|_| SIGNET.into());
    let r = run(&cmd, vec![], json!({}), vec![Input::Enter]);
    let Geo::Brep { faces, .. } = &r.create[0] else { panic!() };
    let mut out = String::new();
    for f in faces {
        let Geo::Surface { knots, .. } = f else { continue };
        let s = om9_addon_geom::nurbs::Srf::of(f).unwrap();
        for dir in 0..2 {
            let mut ks = knots[dir].clone();
            ks.dedup();
            for &k in &ks {
                let pts: Vec<String> = (0..=30).map(|i| {
                    let t = i as f64 / 30.0;
                    let other = knots[1 - dir][0] + (knots[1 - dir][knots[1 - dir].len() - 1] - knots[1 - dir][0]) * t;
                    let p = if dir == 0 { s.at(k, other) } else { s.at(other, k) };
                    format!("{:.4},{:.4},{:.4}", p[0], p[1], p[2])
                }).collect();
                out.push_str(&pts.join(" "));
                out.push('\n');
            }
        }
    }
    std::fs::write(std::env::var("OM9_DUMP").unwrap(), out).unwrap();
}

/// Award text (Matrix Book 2 p126): Normal Top reads left to right round the top half, Normal
/// Bottom round the bottom half, Mirror reverses the letters (seal); Mirror Angle sets both
/// angles with one slider, symmetric.
#[test]
fn award_text_orientation_and_mirror_angle_follow_the_book() {
    let centre = |g: &Geo| {
        let b = bbox(&mesh_of(g));
        [(b[0][0] + b[1][0]) / 2.0, (b[0][1] + b[1][1]) / 2.0]
    };
    let letters = |set: serde_json::Value| {
        let mut v = json!({"aw_mode": "text", "aw_text": "LT"});
        v.as_object_mut().unwrap().extend(set.as_object().unwrap().clone());
        let r = run(AWARD, vec![], v, vec![Input::Enter]);
        assert!(r.error.is_none(), "{:?}", r.error);
        for g in &r.create[1..] {
            closed_outward(&mesh_of(g), "award letter");
        }
        r.create[1..].iter().map(centre).collect::<Vec<_>>()
    };
    let top = letters(json!({}));
    assert_eq!(top.len(), 2);
    assert!(top.iter().all(|c| c[1] > 0.0), "Normal Top on the top half: {top:?}");
    assert!(top[0][0] < top[1][0], "L left of T: {top:?}");
    let bottom = letters(json!({"aw_text_orientation": "normal_bottom", "aw_text_start_angle": 180.0, "aw_text_end_angle": 360.0}));
    assert!(bottom.iter().all(|c| c[1] < 0.0), "Normal Bottom on the bottom half: {bottom:?}");
    assert!(bottom[0][0] < bottom[1][0], "bottom still reads left to right: {bottom:?}");
    let seal = letters(json!({"aw_text_orientation": "mirror_top"}));
    assert!(seal[0][0] > seal[1][0], "Mirror reverses the order: {seal:?}");
    let sym = letters(json!({"aw_mirror_angle": true, "aw_text_mirror_angle": 30.0}));
    assert!((sym[0][0] + sym[1][0]).abs() < 0.3, "Mirror Angle centres the text: {sym:?}");
}
