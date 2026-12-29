// SPDX-License-Identifier: LGPL-2.1-or-later
use super::*;
use om9_addon_abi::session::{Plane, SelectedMesh};
use serde_json::Value;

fn event(command: &str, input: Input, selection: Vec<Selected>) -> Event {
    Event {
        command: command.into(),
        input,
        state: Value::Null,
        plane: Plane::default(),
        selection,
        pick: None,
        settings: Default::default(),
    }
}

/// Run a command: start, then the inputs; returns the last reply.
fn run(command: &str, selection: Vec<Selected>, inputs: Vec<Input>) -> Reply {
    let mut e = event(command, Input::Start, selection);
    let mut r = TransformTools::step(&e).unwrap();
    for i in inputs {
        e.state = r.state.clone();
        e.input = i;
        r = TransformTools::step(&e).unwrap();
        assert!(r.error.is_none(), "{command}: {:?} ({})", r.error, r.prompt);
    }
    r
}

fn pt(p: Vec3) -> Input {
    Input::Point { point: p }
}
fn num(v: f64) -> Input {
    Input::Text { text: fmt(v) }
}

fn line(id: &str, a: Vec3, b: Vec3) -> Selected {
    Selected {
        id: id.into(),
        kind: "curve".into(),
        name: "Line".into(),
        bbox: [
            [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])],
            [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])],
        ],
        points: vec![a, b],
        exact: Some(Geo::Line { start: a, end: b }),
        ..Default::default()
    }
}

fn polyline(id: &str, pts: Vec<Vec3>, closed: bool) -> Selected {
    let mut b = [[f64::MAX; 3], [f64::MIN; 3]];
    for p in &pts {
        for i in 0..3 {
            b[0][i] = b[0][i].min(p[i]);
            b[1][i] = b[1][i].max(p[i]);
        }
    }
    let mut poles = pts.clone();
    if closed {
        poles.push(pts[0]);
    }
    Selected {
        id: id.into(),
        kind: "curve".into(),
        name: "Polyline".into(),
        bbox: b,
        points: pts.clone(),
        closed,
        exact: Some(Geo::Nurbs {
            degree: 1,
            knots: om9_addon_geom::clamped_uniform(poles.len(), 1),
            points: poles,
            weights: Vec::new(),
        }),
        ..Default::default()
    }
}

fn box_mesh(id: &str, lo: Vec3, hi: Vec3) -> Selected {
    let m = om9_addon_geom::mesh::cuboid(lo, hi);
    Selected {
        id: id.into(),
        kind: "mesh".into(),
        name: "Box".into(),
        bbox: [lo, hi],
        mesh: Some(SelectedMesh {
            vertices: m.vertices,
            triangles: m.triangles,
        }),
        ..Default::default()
    }
}

fn first_matrix(r: &Reply) -> [f64; 16] {
    let op = r.transform.as_ref().unwrap();
    op.matrices
        .first()
        .copied()
        .unwrap_or_else(|| op.per_object[0].matrix)
}

fn close(a: Vec3, b: Vec3) -> bool {
    dist(a, b) < 1e-6
}

#[test]
fn matrices() {
    let sel = vec![line("a", [0.0; 3], [1.0, 0.0, 0.0])];
    let r = run(
        NONUNIFORM,
        sel.clone(),
        vec![
            Input::Selection,
            pt([1.0, 1.0, 0.0]),
            num(2.0),
            num(3.0),
            num(1.0),
        ],
    );
    assert!(r.done);
    assert!(close(
        apply(&first_matrix(&r), [2.0, 2.0, 1.0]),
        [3.0, 4.0, 1.0]
    ));
    let r = run(
        ORIENT2,
        sel.clone(),
        vec![
            Input::Selection,
            pt([0.0; 3]),
            pt([1.0, 0.0, 0.0]),
            pt([5.0, 5.0, 0.0]),
            pt([5.0, 7.0, 0.0]),
        ],
    );
    assert!(close(
        apply(&first_matrix(&r), [1.0, 0.0, 0.0]),
        [5.0, 6.0, 0.0]
    ));
    let r = run(
        ORIENT2,
        sel.clone(),
        vec![
            Input::Selection,
            Input::Option {
                name: "Scale".into(),
                value: None,
            },
            pt([0.0; 3]),
            pt([1.0, 0.0, 0.0]),
            pt([5.0, 5.0, 0.0]),
            pt([5.0, 7.0, 0.0]),
        ],
    );
    assert!(
        close(apply(&first_matrix(&r), [1.0, 0.0, 0.0]), [5.0, 7.0, 0.0]),
        "scaled"
    );
    let r = run(
        ORIENT3,
        sel.clone(),
        vec![
            Input::Selection,
            pt([0.0; 3]),
            pt([1.0, 0.0, 0.0]),
            pt([0.0, 1.0, 0.0]),
            pt([0.0; 3]),
            pt([0.0, 0.0, 1.0]),
            pt([1.0, 0.0, 0.0]),
        ],
    );
    assert!(close(
        apply(&first_matrix(&r), [0.0, 1.0, 0.0]),
        [1.0, 0.0, 0.0]
    ));
    let r = run(
        SHEAR,
        sel.clone(),
        vec![
            Input::Selection,
            pt([0.0; 3]),
            pt([1.0, 0.0, 0.0]),
            num(45.0),
        ],
    );
    assert!(close(
        apply(&first_matrix(&r), [0.0, 2.0, 0.0]),
        [2.0, 2.0, 0.0]
    ));
}

fn opt(name: &str, value: &str) -> Input {
    Input::Option { name: name.into(), value: Some(value.into()) }
}

/// A flat 3 × 3 sheet of control points, 10 mm square, degree 2.
fn sheet(id: &str) -> Selected {
    let points = (0..9).map(|k| [(k / 3) as f64 * 5.0, (k % 3) as f64 * 5.0, 0.0]).collect();
    Selected { id: id.into(), kind: "surface".into(), bbox: [[0.0; 3], [10.0, 10.0, 0.0]],
        exact: Some(Geo::Surface { degree: [2, 2], size: [3, 3], points, weights: vec![], knots: [vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0], vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0]] }), ..Default::default() }
}

#[test]
fn move_uvn_moves_control_points_along_the_surface() {
    let points = |inputs: Vec<Input>| -> Vec<Vec3> {
        let r = run(MOVE_UVN, vec![sheet("s")], inputs);
        assert!(r.done, "{}", r.prompt);
        let Geo::Surface { points, .. } = &r.replace[0].geo else { panic!() };
        points.clone()
    };
    let p = points(vec![pt([10.0, 10.0, 0.0]), opt("N", "2"), opt("U", "1"), Input::Enter]);
    assert!(close(p[8], [11.0, 10.0, 2.0]), "{p:?}");
    assert!(close(p[7], [10.0, 5.0, 0.0]));
    // The other side as a mirror image; then a second pick goes on from there.
    let p = points(vec![opt("USymmetry", "Yes"), pt([10.0, 0.0, 0.0]), opt("U", "1"), opt("N", "3"), opt("USymmetry", "No"), pt([10.0, 0.0, 0.0]), opt("Pick", "VRow"), pt([5.0, 5.0, 0.0]), opt("N", "1"), Input::Enter]);
    assert!(close(p[6], [11.0, 0.0, 3.0]) && close(p[0], [-1.0, 0.0, 3.0]), "{p:?}");
    assert!([3, 4, 5].iter().all(|&k| (p[k][2] - 1.0).abs() < 0.05), "{p:?}");
    let p = points(vec![pt([5.0, 5.0, 0.0]), opt("N", "4"), opt("Smooth", ""), Input::Enter]);
    assert!((p[4][2] - 2.0).abs() < 1e-6, "{p:?}");
}

#[test]
fn soft_move_from_a_curve_and_orient_with_prompts_and_a_tube_of_flow() {
    let r = run(SOFT_MOVE, vec![sheet("s")], vec![]);
    let mut e = event(SOFT_MOVE, opt("From", "Curves"), vec![sheet("s")]);
    e.state = r.state;
    let mut r = TransformTools::step(&e).unwrap();
    e.selection.push(line("c", [0.0, 0.0, 0.0], [0.0, 10.0, 0.0]));
    for i in [Input::Selection, Input::Enter, num(6.0), pt([0.0, 0.0, 3.0])] {
        e.state = r.state.clone(); e.input = i;
        r = TransformTools::step(&e).unwrap();
        assert!(r.error.is_none(), "{:?} {}", r.error, r.prompt);
    }
    assert!(r.done, "{}", r.prompt);
    let z = |x: f64, y: f64| om9_addon_geom::nurbs::Srf::of(&r.replace[0].geo).unwrap().at_st(x, y)[2];
    assert!((z(0.0, 0.1) - 3.0).abs() < 0.02 && (z(0.0, 0.9) - 3.0).abs() < 0.02 && z(0.9, 0.5).abs() < 0.02, "{} {}", z(0.0, 0.1), z(0.9, 0.5));

    let target = Selected { mesh: Some(SelectedMesh { vertices: vec![[0.0; 3], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0], [0.0, 10.0, 0.0]], triangles: vec![[0, 1, 2], [0, 2, 3]] }), ..sheet("t") };
    // Shown with clicks, or typed as numbers.
    let typed = |t: &str| Input::Text { text: t.into() };
    for shown in [(pt([5.0, 9.0, 0.0]), pt([5.0, 6.0, 0.0])), (typed("2"), typed("90"))] {
        let mut e = event(ORIENT_SURFACE, Input::Start, vec![line("l", [20.0, 0.0, 0.0], [22.0, 0.0, 0.0])]);
        let mut r = TransformTools::step(&e).unwrap();
        for i in [opt("PromptScale", "Yes"), opt("PromptRotation", "Yes"), opt("Copy", "No"), pt([20.0, 0.0, 0.0]), pt([22.0, 0.0, 0.0]), Input::Selection, pt([5.0, 5.0, 0.0]), shown.0, shown.1] {
            if matches!(i, Input::Selection) { e.selection.push(target.clone()); }
            e.state = r.state.clone(); e.input = i;
            r = TransformTools::step(&e).unwrap();
            assert!(r.error.is_none(), "{:?} {}", r.error, r.prompt);
        }
        assert!(r.done, "{}", r.prompt);
        let m = r.transform.unwrap().per_object[0].matrix;
        assert!(close(apply(&m, [22.0, 0.0, 0.0]), [5.0, 9.0, 0.0]), "{:?}", apply(&m, [22.0, 0.0, 0.0]));
    }

    let long = line("o", [0.0, -20.0, 0.0], [0.0, 20.0, 0.0]);
    let mut e = event(FLOW_CURVE, Input::Start, vec![long]);
    let mut r = TransformTools::step(&e).unwrap();
    let (a, b) = (line("a", [-10.0, 0.0, 0.0], [10.0, 0.0, 0.0]), line("b", [-10.0, 0.0, 5.0], [10.0, 0.0, 5.0]));
    for i in [Some(opt("Local", "Yes")), None, None] {
        let step = i.unwrap_or_else(|| { let c = if e.selection.len() == 1 { a.clone() } else { b.clone() }; e.selection.push(c); Input::Selection });
        e.state = r.state.clone(); e.input = step;
        r = TransformTools::step(&e).unwrap();
        assert!(r.error.is_none(), "{:?} {}", r.error, r.prompt);
    }
    assert!(r.done, "{}", r.prompt);
    let at = |t| om9_addon_geom::eval_geo(&r.copies[0].geo, t).unwrap();
    assert!(close(at(0.0), [0.0, -20.0, 0.0]) && (at(0.5)[2] - 5.0).abs() < 0.02, "{:?} {:?}", at(0.0), at(0.5));
}

#[test]
fn stones_turn_down_about_their_own_girdle() {
    let gem = om9_addon_geom::gems::Gem::new(om9_addon_geom::gems::Cut::Round, 2.0, 2.0);
    let f = Frame::new([5.0, 0.0, 1.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    let s = Selected {
        id: "g".into(),
        kind: "mesh".into(),
        gem: Some(gem.record(&f, "t", "diamond")),
        ..Default::default()
    };
    let r = TransformTools::step(&event(DOWN_FACING, Input::Enter, vec![s])).unwrap();
    let m = first_matrix(&r);
    assert!(
        close(apply(&m, [5.0, 0.0, 2.0]), [5.0, 0.0, 0.0]),
        "table flips below the girdle"
    );
    assert!(
        close(apply(&m, [5.0, 0.0, 1.0]), [5.0, 0.0, 1.0]),
        "girdle center stays"
    );
}

#[test]
fn bend_keeps_the_spine_length() {
    // A 10 mm bar bent 180° toward +z becomes a half circle of radius 10/π.
    let p = bend_point(
        [10.0, 0.0, 0.0],
        [0.0; 3],
        [10.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        180.0,
    );
    let r = 10.0 / PI;
    assert!(close(p, [0.0, 0.0, 2.0 * r]), "{p:?}");
    let mid = bend_point(
        [5.0, 0.0, 0.0],
        [0.0; 3],
        [10.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        180.0,
    );
    assert!(close(mid, [r, 0.0, r]), "{mid:?}");
    let sel = vec![line("a", [0.0; 3], [10.0, 0.0, 0.0])];
    let r = run(
        BEND,
        sel,
        vec![
            Input::Selection,
            pt([0.0; 3]),
            pt([10.0, 0.0, 0.0]),
            num(90.0),
        ],
    );
    assert!(r.done);
    let Geo::Nurbs { points, .. } = &r.replace[0].geo else {
        panic!("{:?}", r.replace[0].geo)
    };
    assert!(
        points.last().unwrap()[2] > 1.0,
        "the end lifted toward the normal"
    );
}

#[test]
fn taper_twist_maelstrom_soft_move() {
    let p = taper_point([10.0, 2.0, 0.0], [0.0; 3], [10.0, 0.0, 0.0], 1.0, 0.5);
    assert!(close(p, [10.0, 1.0, 0.0]));
    let p = twist_point([10.0, 1.0, 0.0], [0.0; 3], [10.0, 0.0, 0.0], 90.0);
    assert!(close(p, [10.0, 0.0, 1.0]), "{p:?}");
    let p = maelstrom_point([1.0, 0.0, 0.0], [0.0; 3], [0.0, 0.0, 1.0], 0.0, 2.0, 90.0);
    let expected = 90.0f64.to_radians() * 0.5;
    assert!(close(p, [expected.cos(), expected.sin(), 0.0]));
    assert_eq!(
        maelstrom_point([3.0, 0.0, 0.0], [0.0; 3], [0.0, 0.0, 1.0], 0.0, 2.0, 90.0),
        [3.0, 0.0, 0.0]
    );
    // Meshes deform through their triangles.
    let r = run(
        TAPER,
        vec![box_mesh("b", [0.0, -1.0, -1.0], [10.0, 1.0, 1.0])],
        vec![
            Input::Selection,
            pt([0.0; 3]),
            pt([10.0, 0.0, 0.0]),
            num(1.0),
            num(0.5),
        ],
    );
    let Geo::Mesh { vertices, .. } = &r.replace[0].geo else {
        panic!()
    };
    assert!(vertices.iter().any(|v| close(*v, [10.0, 0.5, 0.5])));
}

#[test]
fn set_points_and_project() {
    let sel = vec![line("a", [0.0, 0.0, 1.0], [10.0, 0.0, 5.0])];
    let r = run(
        SET_POINTS,
        sel.clone(),
        vec![Input::Selection, pt([0.0, 0.0, 3.0])],
    );
    // A line stays a line (the map is affine on it).
    let Geo::Line { start, end } = &r.replace[0].geo else {
        panic!("{:?}", r.replace[0].geo)
    };
    assert!((start[2] - 3.0).abs() < 1e-9 && (end[2] - 3.0).abs() < 1e-9);
    let r = TransformTools::step(&event(PROJECT_CPLANE, Input::Enter, sel)).unwrap();
    let Geo::Line { start, end } = &r.replace[0].geo else {
        panic!()
    };
    assert!(start[2].abs() < 1e-9 && end[2].abs() < 1e-9);
}

/// Run a command with objects selected before it and targets clicked (id and place) or other
/// inputs during it, as the window does: a click adds to the selection.
fn run_with(command: &str, objects: Vec<Selected>, steps: Vec<Step>) -> Reply {
    let mut e = event(command, Input::Start, objects);
    let mut r = TransformTools::step(&e).unwrap();
    for s in steps {
        assert!(!r.done, "{command} ended early: {:?}", r.messages);
        e.state = r.state.clone();
        (e.input, e.pick) = match s {
            Step::Pick(sel, at) => { e.selection.push(sel); (Input::Selection, Some(at)) }
            Step::Do(i) => (i, None),
        };
        r = TransformTools::step(&e).unwrap();
        assert!(r.error.is_none(), "{command}: {:?} ({})", r.error, r.prompt);
    }
    r
}

enum Step {
    Pick(Selected, Vec3),
    Do(Input),
}
use Step::{Do, Pick};

fn set(name: &str, value: &str) -> Step {
    Do(Input::Option { name: name.into(), value: Some(value.into()) })
}

fn ring(id: &str) -> Selected {
    let at = |a: f64| [10.0 * a.cos(), 0.0, 10.0 * a.sin()];
    Selected {
        id: id.into(), kind: "curve".into(), closed: true, bbox: [[-10.0, 0.0, -10.0], [10.0, 0.0, 10.0]],
        points: (0..256).map(|i| at(std::f64::consts::TAU * i as f64 / 256.0)).collect(),
        exact: Some(Geo::Circle { center: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 0.0, 1.0], radius: 10.0 }),
        ..Default::default()
    }
}

fn plane(id: &str, a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> Selected {
    let bbox = [a, b, c, d].iter().fold([[f64::MAX; 3], [f64::MIN; 3]], |mut x, p| {
        for i in 0..3 { x[0][i] = x[0][i].min(p[i]); x[1][i] = x[1][i].max(p[i]); }
        x
    });
    Selected { id: id.into(), kind: "surface".into(), bbox, exact: Some(quad(a, b, c, d)),
        mesh: Some(SelectedMesh { vertices: vec![a, b, c, d], triangles: vec![[0, 1, 2], [0, 2, 3]] }), ..Default::default() }
}

fn bar(x: f64, y: f64, z: f64) -> Selected {
    let p = |i: f64, j: f64, k: f64| [i * x, j * y - y / 2.0, k * z];
    let faces = vec![
        quad(p(0., 0., 0.), p(1., 0., 0.), p(1., 1., 0.), p(0., 1., 0.)),
        quad(p(0., 0., 1.), p(1., 0., 1.), p(1., 1., 1.), p(0., 1., 1.)),
        quad(p(0., 0., 0.), p(1., 0., 0.), p(1., 0., 1.), p(0., 0., 1.)),
        quad(p(0., 1., 0.), p(1., 1., 0.), p(1., 1., 1.), p(0., 1., 1.)),
        quad(p(0., 0., 0.), p(0., 1., 0.), p(0., 1., 1.), p(0., 0., 1.)),
        quad(p(1., 0., 0.), p(1., 1., 0.), p(1., 1., 1.), p(1., 0., 1.)),
    ];
    let mut s = box_mesh("bar", p(0., 0., 0.), p(1., 1., 1.));
    s.kind = "brep".into();
    s.exact = Some(Geo::Brep { faces, solid: true, display: None });
    s
}

#[test]
fn flow_along_curve_wraps_a_bar_into_a_ring() {
    let base = line("base", [0.0; 3], [20.0, 0.0, 0.0]);
    let started = std::time::Instant::now();
    let r = run_with(FLOW_CURVE, vec![bar(20.0, 3.0, 2.0)], vec![
        set("Stretch", "Yes"), Pick(base.clone(), [1.0, 0.0, 0.0]), Pick(ring("ring"), [10.0, 0.0, 0.0])]);
    assert!(r.done);
    // Copy=Yes: the bar stays, its copy is the ring.
    let Geo::Brep { faces, solid, .. } = &r.copies[0].geo else { panic!() };
    // The two ends met inside the ring: no faces there.
    assert!(*solid && faces.len() == 4, "{} faces", faces.len());
    for (face, radius) in [(0, 10.0), (1, 12.0)] {
        let s = om9_addon_geom::nurbs::Srf::of(&faces[face]).unwrap();
        for i in 0..=60 {
            let q = s.at_st(i as f64 / 60.0, 0.3);
            assert!((q[0].hypot(q[2]) - radius).abs() < 1e-3 && q[1].abs() < 1.51, "{q:?}");
        }
    }
    eprintln!("flow: {:?}", started.elapsed());
    // Not stretched, from the other end: 5 mm of it stays 5 mm.
    let r = run_with(FLOW_CURVE, vec![line("a", [2.0, 1.0, 0.5], [7.0, 1.0, 0.5])], vec![
        set("Copy", "No"), Pick(base, [19.0, 0.0, 0.0]), Pick(line("t", [0.0; 3], [0.0, 30.0, 0.0]), [0.0, 29.0, 0.0])]);
    let g = &r.replace[0].geo;
    let (a, b) = (om9_addon_geom::eval_geo(g, 0.0).unwrap(), om9_addon_geom::eval_geo(g, 1.0).unwrap());
    assert!((dist(a, b) - 5.0).abs() < 1e-9 && (a[1] - 12.0).abs() < 1e-9 && (a[2] - 0.5).abs() < 1e-9, "{a:?} {b:?}");
}

#[test]
fn flow_along_surface_matches_the_clicked_corners() {
    let base = plane("base", [0.0; 3], [10.0, 0.0, 0.0], [10.0, 5.0, 0.0], [0.0, 5.0, 0.0]);
    let target = plane("target", [0.0, 0.0, 20.0], [20.0, 0.0, 20.0], [20.0, 5.0, 30.0], [0.0, 5.0, 30.0]);
    let r = run_with(FLOW_SURFACE, vec![line("a", [1.0, 1.0, 0.0], [9.0, 1.0, 0.0])], vec![
        Pick(base.clone(), [0.1, 0.1, 0.0]), Pick(target.clone(), [0.1, 0.1, 20.1])]);
    let at = |r: &Reply, t: f64| om9_addon_geom::eval_geo(&r.copies[0].geo, t).unwrap();
    assert!(dist(at(&r, 0.0), [2.0, 1.0, 22.0]) < 1e-6, "{:?}", at(&r, 0.0));
    let r = run_with(FLOW_SURFACE, vec![line("a", [1.0, 1.0, 0.0], [9.0, 1.0, 0.0])], vec![
        Pick(base, [0.1, 0.1, 0.0]), Pick(target, [19.0, 0.1, 20.1])]);
    assert!(dist(at(&r, 0.0), [18.0, 1.0, 22.0]) < 1e-6, "{:?}", at(&r, 0.0));
}

#[test]
fn arrays_follow_curves_and_surfaces() {
    let obj = || box_mesh("o", [9.5, -0.5, -0.5], [10.5, 0.5, 0.5]);
    let first = |r: &Reply, k: usize, p: Vec3| apply(&r.transform.as_ref().unwrap().per_object[k].matrix, p);
    // Round a ring: the first object stays, seven more stand outward.
    let r = run_with(ARRAY_CURVE, vec![obj()], vec![Pick(ring("c"), [10.0, 0.0, 0.0]), Do(num(8.0)), Do(Input::Enter)]);
    assert_eq!(r.transform.as_ref().unwrap().per_object.len(), 7);
    assert!(dist(first(&r, 1, [11.0, 0.0, 0.0]), [0.0, 0.0, 11.0]) < 1e-4, "{:?}", first(&r, 1, [11.0, 0.0, 0.0]));
    // By distance, not turned, brought from elsewhere by a base point.
    let r = run_with(ARRAY_CURVE, vec![obj()], vec![
        set("Basepoint", "Yes"), Do(pt([10.0, 0.0, 0.0])), Pick(line("l", [0.0; 3], [0.0, 10.0, 0.0]), [0.0, 0.1, 0.0]),
        set("Method", "Distance"), set("Distance", "2.5"), set("Orientation", "NoRotation"), Do(Input::Enter)]);
    assert_eq!(r.transform.as_ref().unwrap().per_object.len(), 5);
    assert!(dist(first(&r, 4, [10.0, 0.0, 0.0]), [0.0, 10.0, 0.0]) < 1e-9);
    // Over a tilted plane, corner to corner, upright to it.
    let slope = plane("s", [-20.0, -20.0, 0.0], [20.0, -20.0, 4.0], [20.0, 20.0, 4.0], [-20.0, 20.0, 0.0]);
    let r = run_with(ARRAY_SURFACE, vec![obj()], vec![Do(pt([10.0, 0.0, 0.0])), Do(Input::Enter), Pick(slope.clone(), [0.0, 0.0, 2.0]), Do(num(3.0)), Do(num(2.0))]);
    assert_eq!(r.transform.as_ref().unwrap().per_object.len(), 6);
    assert!(dist(first(&r, 5, [10.0, 0.0, 0.0]), [20.0, 20.0, 4.0]) < 1e-6);
    let up = sub(first(&r, 5, [10.0, 0.0, 1.0]), first(&r, 5, [10.0, 0.0, 0.0]));
    assert!(dist(up, unit([-0.1, 0.0, 1.0])) < 1e-6, "{up:?}");
    let r = run_with(ARRAY_CURVE_SURFACE, vec![obj()], vec![
        Do(pt([10.0, 0.0, 0.0])), Pick(line("p", [-20.0, 0.0, 0.0], [20.0, 0.0, 4.0]), [-19.0, 0.0, 0.0]), Pick(slope, [0.0, 0.0, 2.0]),
        set("Divide", "5"), Do(Input::Enter)]);
    assert_eq!(r.transform.as_ref().unwrap().per_object.len(), 5);
    assert!(dist(first(&r, 1, [10.0, 0.0, 0.0]), [-10.0, 0.0, 1.0]) < 1e-6);
}

#[test]
fn objects_are_placed_on_surfaces_and_curves() {
    let slope = || plane("s", [-20.0, -20.0, 0.0], [20.0, -20.0, 4.0], [20.0, 20.0, 4.0], [-20.0, 20.0, 0.0]);
    let obj = || box_mesh("o", [-0.5, -0.5, 0.0], [0.5, 0.5, 1.0]);
    let start = |id: Vec<Step>| [vec![Do(pt([0.0; 3])), Do(pt([1.0, 0.0, 0.0])), Pick(slope(), [0.0, 0.0, 2.0])], id].concat_steps();
    let r = run_with(ORIENT_SURFACE, vec![obj()], start(vec![Do(pt([0.0, 0.0, 0.0])), Do(pt([10.0, 0.0, 0.0])), Do(pt([-10.0, 5.0, 0.0])), Do(Input::Undo), Do(Input::Enter)]));
    let op = r.transform.as_ref().unwrap();
    assert!(op.keep_original && op.per_object.len() == 2, "two copies after one Undo");
    assert!(dist(apply(&op.per_object[1].matrix, [0.0; 3]), [10.0, 0.0, 3.0]) < 1e-6);
    // Copy=No ends with the first click; Flip puts it under the surface.
    let r = run_with(ORIENT_SURFACE, vec![obj()], start(vec![set("Copy", "No"), set("Flip", "Yes"), Do(pt([0.0; 3]))]));
    assert!(r.done && !r.transform.as_ref().unwrap().keep_original);
    assert!(apply(&first_matrix(&r), [0.0, 0.0, 1.0])[2] < 2.0);
    // Splop on a flat slope keeps lengths; Size gives the sphere's radius there.
    let r = run_with(SPLOP, vec![line("a", [1.0, 0.0, 0.0], [2.0, 0.0, 0.0])], vec![
        Do(pt([0.0; 3])), Do(num(2.0)), Pick(slope(), [0.0, 0.0, 2.0]), set("Size", "4"), Do(pt([0.0; 3])), Do(pt([5.0, 5.0, 0.0])), Do(Input::Enter)]);
    assert_eq!(r.copies.len(), 2);
    let (a, b) = (om9_addon_geom::eval_geo(&r.copies[0].geo, 0.0).unwrap(), om9_addon_geom::eval_geo(&r.copies[0].geo, 1.0).unwrap());
    assert!((dist(a, b) - 2.0).abs() < 1e-6 && dist(a, add([0.0, 0.0, 2.0], scale(unit([1.0, 0.0, 0.1]), 2.0))) < 1e-6, "{a:?} {b:?}");
    // A profile drawn in Looking Down stands across the ring, its top outward.
    let r = run_with(ORIENT_PERP, vec![obj()], vec![Do(pt([0.0; 3])), Pick(ring("c"), [10.0, 0.0, 0.0]), Do(pt([0.0, 0.0, 9.0])), Do(Input::Enter)]);
    assert!(dist(apply(&first_matrix(&r), [0.0, 1.0, 0.0]), [0.0, 0.0, 11.0]) < 1e-4, "{:?}", apply(&first_matrix(&r), [0.0, 1.0, 0.0]));
    assert!(apply(&first_matrix(&r), [1.0, 0.0, 0.0])[1].abs() > 0.999);
}

trait Joined { fn concat_steps(self) -> Vec<Step>; }
impl<const N: usize> Joined for [Vec<Step>; N] { fn concat_steps(self) -> Vec<Step> { self.into_iter().flatten().collect() } }

#[test]
fn symmetry_makes_the_halves_meet_smoothly() {
    let r = run_with(SYMMETRY, vec![], vec![
        Pick(line("a", [1.0, 2.0, 0.0], [8.0, 6.0, 0.0]), [1.0, 2.0, 0.0]), Do(pt([0.0; 3])), Do(pt([0.0, 5.0, 0.0]))]);
    let at = |g: &Geo, t: f64| om9_addon_geom::eval_geo(g, t).unwrap();
    let (a, b) = (&r.replace[0].geo, &r.copies[0].geo);
    assert!(at(a, 0.0)[0].abs() < 1e-12 && dist(at(a, 0.0), at(b, 0.0)) < 1e-12);
    let t = unit(sub(at(a, 1e-6), at(a, 0.0)));
    assert!((t[0].abs() - 1.0).abs() < 1e-5, "crosses at a right angle: {t:?}");
    assert!(dist(at(b, 1.0), [-8.0, 6.0, 0.0]) < 1e-9);
}

#[test]
fn smart_flow_ties_two_surfaces() {
    use om9_addon_abi::session::SmartFlowOp;
    let a = || plane("base", [0.0; 3], [10.0, 0.0, 0.0], [10.0, 5.0, 0.0], [0.0, 5.0, 0.0]);
    let b = || plane("dest", [0.0, 0.0, 20.0], [20.0, 0.0, 20.0], [20.0, 5.0, 30.0], [0.0, 5.0, 30.0]);
    let r = run_with(SMART_FLOW, vec![], vec![Pick(a(), [1.0, 1.0, 0.0]), Pick(b(), [1.0, 1.0, 22.0])]);
    let Some(SmartFlowOp::Link { base, dest, options }) = r.smart_flow else { panic!() };
    assert!(base.as_deref() == Some("base") && dest == "dest" && options.around);
    // Autobase: from the surface selected before the command, true to its size.
    let r = run_with(SMART_FLOW, vec![b()], vec![set("Autobase", "Yes")]);
    assert!(r.done && matches!(r.smart_flow, Some(SmartFlowOp::Link { base: None, .. })));
    let s = om9_addon_geom::nurbs::Srf::of(&r.create[0]).unwrap();
    assert!((dist(s.at_st(0.0, 0.0), s.at_st(1.0, 0.0)) - 20.0).abs() < 1e-6);
    assert!((dist(s.at_st(0.0, 0.0), s.at_st(0.0, 1.0)) - 125.0f64.sqrt()).abs() < 1e-6);
}

#[test]
fn cage_edit_moves_points_and_keeps_what_it_holds() {
    use om9_addon_abi::session::{CAGE_EDIT_KEY, CageOp};
    let obj = box_mesh("o", [0.0; 3], [2.0, 2.0, 2.0]);
    // A bounding box of 4 × 4 × 2 points, its top layer lifted by 1.
    let r = run(CAGE_EDIT, vec![obj.clone()], vec![opt("ZPointCount", "2"), Input::Enter, opt("Pick", "XYLayer"),
        pt([0.0, 0.0, 2.0]), pt([0.0, 0.0, 3.0]), Input::Enter]);
    assert!(r.done, "{}", r.prompt);
    let top = |r: &Reply| { let Geo::Mesh { vertices, .. } = &r.replace[0].geo else { panic!() }; vertices.iter().map(|v| v[2]).fold(f64::MIN, f64::max) };
    // The first layer near the click is the bottom one or the top: seen from above they coincide.
    let moved = top(&r);
    assert!((moved - 3.0).abs() < 1e-9 || (moved - 2.0).abs() < 1e-9, "{moved}");
    let Some(CageOp::Keep { id: None, record }) = &r.cage else { panic!() };
    // Its points dragged later: the object starts again from what it was.
    let Geo::Polyline { points, .. } = &r.create[0] else { panic!() };
    let up: Vec<Vec3> = points.iter().map(|p| if p[2] > 1.5 { [p[0], p[1], 5.0] } else { [p[0], p[1], 0.0] }).collect();
    let cage = Selected { gem: Some(json!({ CAGE_EDIT_KEY: record })), exact: Some(Geo::Polyline { points: up.clone(), closed: false }), ..polyline("cage", up, false) };
    let Geo::Mesh { vertices, triangles, .. } = &r.replace[0].geo else { panic!() };
    let shaped = Selected { mesh: Some(SelectedMesh { vertices: vertices.clone(), triangles: triangles.clone() }), ..obj };
    let r = run(CAGE_EDIT, vec![shaped, cage.clone()], vec![Input::Enter]);
    assert!(r.done && (top(&r) - 5.0).abs() < 1e-9, "{} {}", r.prompt, top(&r));
    let r = run(RELEASE_CAGE, vec![cage], vec![Input::Enter]);
    assert!(matches!(&r.cage, Some(CageOp::Release { ids }) if ids == &["cage"]) || !r.done);
}

#[test]
fn cages_are_drawn_or_put_round_what_is_selected() {
    let r = run(CREATE_CAGE, vec![], vec![opt("XPointCount", "5"), pt([0.0; 3]), pt([4.0, 6.0, 0.0]), num(3.0)]);
    assert!(r.done && r.messages[0].contains("80 points"), "{:?}", r.messages);
    let r = run(CREATE_CAGE, vec![box_mesh("o", [0.0; 3], [2.0, 2.0, 2.0])], vec![Input::Enter]);
    assert!(r.done && r.messages[0].contains("64 points"), "{} {:?}", r.prompt, r.messages);
}

/// A planar quad face as a degree-1 NURBS surface.
fn quad(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> Geo {
    Geo::Surface {
        degree: [1, 1],
        size: [2, 2],
        points: vec![a, d, b, c],
        weights: Vec::new(),
        knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
    }
}

#[test]
fn bent_solid_stays_a_smooth_solid() {
    // A 20 × 4 × 2 box as a B-Rep of six faces (as the host sends it with brep_data).
    let (x, y, z) = (20.0, 4.0, 2.0);
    let p = |i: f64, j: f64, k: f64| [i * x, j * y, k * z];
    let faces = vec![
        quad(p(0., 0., 0.), p(1., 0., 0.), p(1., 1., 0.), p(0., 1., 0.)),
        quad(p(0., 0., 1.), p(1., 0., 1.), p(1., 1., 1.), p(0., 1., 1.)),
        quad(p(0., 0., 0.), p(1., 0., 0.), p(1., 0., 1.), p(0., 0., 1.)),
        quad(p(0., 1., 0.), p(1., 1., 0.), p(1., 1., 1.), p(0., 1., 1.)),
        quad(p(0., 0., 0.), p(0., 1., 0.), p(0., 1., 1.), p(0., 0., 1.)),
        quad(p(1., 0., 0.), p(1., 1., 0.), p(1., 1., 1.), p(1., 0., 1.)),
    ];
    let mut sel = box_mesh("box", [0.0; 3], [x, y, z]);
    sel.kind = "brep".into();
    sel.exact = Some(Geo::Brep { faces, solid: true, display: None });
    let r = run(BEND, vec![sel], vec![Input::Selection, pt([0.0; 3]), pt([x, 0.0, 0.0]), num(180.0)]);
    let Geo::Brep { faces, solid, .. } = &r.replace[0].geo else {
        panic!("a solid, not a mesh: {:?}", r.replace[0].geo)
    };
    assert!(*solid && faces.len() == 6);
    // Bent toward the CPlane normal: the bottom face (z = 0) wraps a half cylinder of
    // length 20, radius 20/π about the y axis through (0, *, r); every point of it, not
    // only its control points, lies on that cylinder.
    let r0 = x / PI;
    let s = om9_addon_geom::nurbs::Srf::of(&faces[0]).unwrap();
    for i in 0..=40 {
        for j in 0..=4 {
            let q = s.at_st(i as f64 / 40.0, j as f64 / 4.0);
            let d = (q[0].powi(2) + (q[2] - r0).powi(2)).sqrt();
            assert!((d - r0).abs() < 1e-3, "on the bend: {d} vs {r0}");
        }
    }    let Geo::Surface { size, .. } = &faces[0] else { panic!() };
    assert!(size[0] * size[1] < 2000, "light: {size:?}");
}
#[test]
fn twisted_and_tapered_solids_stay_solids_on_the_exact_shape() {
    let (x, y, z) = (20.0, 4.0, 2.0);
    let p = |i: f64, j: f64, k: f64| [i * x, j * y - y / 2.0, k * z - z / 2.0];
    let faces = vec![
        quad(p(0., 0., 0.), p(1., 0., 0.), p(1., 1., 0.), p(0., 1., 0.)),
        quad(p(0., 0., 1.), p(1., 0., 1.), p(1., 1., 1.), p(0., 1., 1.)),
        quad(p(0., 0., 0.), p(1., 0., 0.), p(1., 0., 1.), p(0., 0., 1.)),
        quad(p(0., 1., 0.), p(1., 1., 0.), p(1., 1., 1.), p(0., 1., 1.)),
        quad(p(0., 0., 0.), p(0., 1., 0.), p(0., 1., 1.), p(0., 0., 1.)),
        quad(p(1., 0., 0.), p(1., 1., 0.), p(1., 1., 1.), p(1., 0., 1.)),
    ];
    let mut sel = box_mesh("box", p(0., 0., 0.), p(1., 1., 1.));
    sel.kind = "brep".into();
    sel.exact = Some(Geo::Brep { faces, solid: true, display: None });
    let axis = (pt([0.0; 3]), pt([x, 0.0, 0.0]));
    // Twist 180°: every point of the top face is where twist_point puts it.
    let r = run(TWIST, vec![sel.clone()], vec![Input::Selection, axis.0.clone(), axis.1.clone(), num(180.0)]);
    let Geo::Brep { faces, solid, .. } = &r.replace[0].geo else { panic!("{:?}", r.replace[0].geo) };
    assert!(*solid);
    let s = om9_addon_geom::nurbs::Srf::of(&faces[1]).unwrap();
    for i in 0..=20 {
        let q = s.at_st(i as f64 / 20.0, 0.5);
        let r = (q[1] * q[1] + q[2] * q[2]).sqrt();
        assert!((r - z / 2.0).abs() < 1e-3, "on the twisted top: {r}");
    }
    // Taper 1 → 0.5: the far end face is half size.
    let r = run(TAPER, vec![sel], vec![Input::Selection, axis.0, axis.1, num(1.0), num(0.5)]);
    let Geo::Brep { faces, .. } = &r.replace[0].geo else { panic!() };
    let s = om9_addon_geom::nurbs::Srf::of(&faces[5]).unwrap();
    let c = s.at_st(1.0, 1.0);
    assert!(close(c, [x, y / 4.0, z / 4.0]), "{c:?}");
}
#[test]
#[ignore]
fn timing() {
    let t = |name: &str, f: &dyn Fn() -> Reply| {
        let s = std::time::Instant::now();
        let r = f();
        let n: usize = r.replace.iter().chain(&r.copies).map(|x| match &x.geo { Geo::Brep { faces, .. } => faces.iter().map(|f| match f { Geo::Surface { size, .. } => size[0] * size[1], _ => 0 }).sum(), _ => 0 }).sum();
        eprintln!("{name}: {:?}, {n} control points", s.elapsed());
    };
    let b = || bar(10.0, 4.0, 2.0);
    t("maelstrom", &|| run_with(MAELSTROM, vec![b()], vec![Do(pt([5.0, 0.0, 0.0])), Do(num(5.0)), Do(num(8.0)), Do(num(90.0))]));
    t("softmove", &|| run_with(SOFT_MOVE, vec![b()], vec![Do(pt([5.0, 0.0, 2.0])), Do(num(4.0)), Do(pt([5.0, 0.0, 4.0]))]));
    t("stretch", &|| run_with(STRETCH, vec![b()], vec![Do(pt([2.0, 0.0, 0.0])), Do(pt([6.0, 0.0, 0.0])), Do(pt([12.0, 0.0, 0.0]))]));
    t("flow", &|| run_with(FLOW_CURVE, vec![b()], vec![Pick(line("l", [0.0; 3], [10.0, 0.0, 0.0]), [0.0; 3]), Pick(ring("r"), [10.0, 0.0, 0.0])]));
}
