// SPDX-License-Identifier: LGPL-2.1-or-later
use super::*;
use om9_addon_abi::session::{Input, Plane, Selected};
use om9_addon_geom::gems::{Cut, Gem};
use om9_addon_geom::mesh::Frame;
use serde_json::{Value, json};

fn event(command: &str, input: Input, settings: Value, selection: Vec<Selected>) -> Event {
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

fn stone(id: &str, d: f64, at: Vec3) -> Selected {
    let gem = Gem::new(Cut::Round, d, d);
    let f = Frame::new(at, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    Selected {
        id: id.into(),
        kind: "mesh".into(),
        name: gem.name(),
        bbox: [[0.0; 3], [1.0; 3]],
        points: Vec::new(),
        closed: false,
        gem: Some(gem.record(&f, "test", "diamond")),
        mesh: None,
        exact: None,
        sub: Vec::new(),
    }
}

fn line_of_stones(n: usize, d: f64, gap: f64) -> Vec<Selected> {
    (0..n)
        .map(|i| stone(&format!("g{i}"), d, [i as f64 * (d + gap), 0.0, 0.0]))
        .collect()
}

fn meshes(r: &Reply) -> Vec<Mesh> {
    // An exact part is checked through the mesh it carries (and as NURBS in its own tests).
    om9_addon_geom::shared::written_out(&r.create).into_iter().map(|(m, _)| m).collect()
}

fn centroid_xy(m: &Mesh) -> [f64; 2] {
    let b = m.bbox();
    [(b[0][0] + b[1][0]) / 2.0, (b[0][1] + b[1][1]) / 2.0]
}

/// Equal stones share one set of parts; written out, each copy is the part its own stone gets,
/// however that stone is turned. A stone of another size gets its own parts.
#[test]
fn equal_stones_share_their_parts() {
    let turned = |id: &str, d: f64, at: Vec3, z: Vec3, x: Vec3| {
        let gem = Gem::new(Cut::Round, d, d);
        Selected { gem: Some(gem.record(&Frame::new(at, z, x), "test", "diamond")), ..stone(id, d, at) }
    };
    let gems = [
        turned("a", 1.0, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        turned("b", 1.0 + 1e-13, [5.0, 2.0, -3.0], [0.3, 0.8, -0.2], [0.0, 1.0, 4.0]),
        turned("c", 1.5, [9.0, 0.0, 0.0], [0.0, 1.0, 1.0], [1.0, 0.0, 0.0]),
        turned("d", 1.0, [-2.0, 0.5, 7.0], [0.0, 0.0, -1.0], [1.0, 1.0, 0.0]),
    ];
    for (command, parts) in [(HEAD, 6), (BEZEL, 1)] {
        let all = Settings::step(&event(command, Input::Enter, json!({}), gems.to_vec())).unwrap();
        let copies = all.create.iter().filter(|g| matches!(g, Geo::Copy { .. })).count();
        assert_eq!((all.create.len(), copies), (4 * parts, 2 * parts), "{command}");
        let alone: Vec<Mesh> = gems
            .iter()
            .flat_map(|g| meshes(&Settings::step(&event(command, Input::Enter, json!({}), vec![g.clone()])).unwrap()))
            .collect();
        for (a, b) in meshes(&all).iter().zip(&alone) {
            // A tube starts its facets anywhere round the wire: middle and volume are the shape's.
            let middle = |m: &Mesh| scale(m.vertices.iter().fold([0.0; 3], |s, p| add(s, *p)), 1.0 / m.vertices.len() as f64);
            assert_eq!(a.triangles.len(), b.triangles.len());
            assert!(dist(middle(a), middle(b)) < 1e-6, "{command} {:?} {:?}", middle(a), middle(b));
            assert!((a.volume() / b.volume() - 1.0).abs() < 1e-3, "{command} {} {}", a.volume(), b.volume());
        }
    }
}

#[test]
fn four_prongs_hug_each_stone() {
    let e = event(PRONG_BUILDER, Input::Enter, json!({"prong_count": 4, "prong_angle": 45}), vec![stone("a", 2.0, [0.0; 3])]);
    let r = Settings::step(&e).unwrap();
    assert!(r.done);
    let m = meshes(&r);
    assert_eq!(m.len(), 4);
    // 25 % of 2 mm = 0.5 mm prongs, 30 % inset: centers at 1 + 0.25 × 0.4 = 1.1 mm.
    for p in &m {
        assert!(p.is_closed());
        let c = centroid_xy(p);
        let r = (c[0] * c[0] + c[1] * c[1]).sqrt();
        assert!((r - 1.1).abs() < 0.02, "{r}");
        assert!((c[0].abs() - c[1].abs()).abs() < 0.02, "at 45°: {c:?}");
        let b = p.bbox();
        assert!((b[1][2] - 0.5).abs() < 1e-6, "height 25 % above the girdle: {}", b[1][2]);
        assert!((b[0][2] + 1.4).abs() < 1e-6, "drop 70 % below");
    }
}

#[test]
fn shared_prongs_sit_between_neighbours() {
    let line = line_of_stones(5, 1.5, 0.15);
    let e = event(PRONG_BUILDER, Input::Enter, json!({"prong_mode": "shared2"}), line.clone());
    let r = Settings::step(&e).unwrap();
    // 4 gaps × 2 shared + 2 ends × 2 = 12 prongs.
    assert_eq!(meshes(&r).len(), 12, "{:?}", r.messages);
    let e = event(PRONG_BUILDER, Input::Enter, json!({"prong_mode": "shared1"}), line);
    let r = Settings::step(&e).unwrap();
    assert_eq!(meshes(&r).len(), 4 + 2);
    // A shared prong between stones 0 and 1 sits at x = 0.75 + 0.075.
    let xs: Vec<f64> = meshes(&r).iter().map(|m| centroid_xy(m)[0]).collect();
    assert!(xs.iter().any(|x| (x - 0.825).abs() < 0.02), "{xs:?}");
}

#[test]
fn a_ring_of_stones_has_no_end_prongs() {
    let n = 12;
    let radius = 5.0;
    let ring: Vec<Selected> = (0..n)
        .map(|i| {
            let a = TAU * i as f64 / n as f64;
            stone(&format!("r{i}"), 2.0, [radius * a.cos(), radius * a.sin(), 0.0])
        })
        .collect();
    let e = event(PRONG_BUILDER, Input::Enter, json!({"prong_mode": "shared2"}), ring);
    assert_eq!(meshes(&Settings::step(&e).unwrap()).len(), 2 * n);
}

#[test]
fn bezel_wraps_the_stone() {
    let e = event(BEZEL, Input::Enter, json!({"bezel_thickness": 0.5}), vec![stone("a", 4.0, [0.0; 3])]);
    let r = Settings::step(&e).unwrap();
    let m = &meshes(&r)[0];
    assert!(m.is_closed() && m.volume() > 0.0);
    let b = m.bbox();
    assert!((b[1][0] - 2.5).abs() < 0.01, "outer radius = girdle + thickness: {}", b[1][0]);
    assert!((b[1][2] - 0.3).abs() < 1e-9, "lip above the girdle");
    // The stone's culet sits inside the bezel depth.
    let gem = Gem::new(Cut::Round, 4.0, 4.0);
    assert!(b[0][2] < gem.top_bottom().1);
}

#[test]
fn head_has_prongs_and_rails() {
    let e = event(HEAD, Input::Enter, json!({"head_count": 6, "head_rails": 2}), vec![stone("a", 6.5, [0.0; 3])]);
    let r = Settings::step(&e).unwrap();
    assert!(r.done);
    let m = &meshes(&r)[0];
    assert!(m.volume() > 0.0);
    assert!(r.messages[0].contains("6 prongs, 2 rails"), "{:?}", r.messages);
}

#[test]
fn beads_follow_the_curve() {
    let line: Vec<Vec3> = vec![[0.0; 3], [10.0, 0.0, 0.0]];
    assert_eq!(bead_positions(&line, false, 0.6, 0.05, 0.0, 1.0).len(), 15);
    let circle: Vec<Vec3> = (0..360)
        .map(|i| {
            let a = TAU * i as f64 / 360.0;
            [5.0 * a.cos(), 5.0 * a.sin(), 0.0]
        })
        .collect();
    let n = bead_positions(&circle, true, 0.6, 0.05, 0.0, 1.0).len();
    assert_eq!(n, (TAU * 5.0 / 0.65).floor() as usize);
    let sel = Selected {
        id: "c".into(),
        kind: "curve".into(),
        name: "c".into(),
        bbox: [[0.0; 3], [1.0; 3]],
        points: line,
        closed: false,
        gem: None,
        mesh: None,
        exact: None,
        sub: Vec::new(),
    };
    let e = event(BEAD_ON_CURVE, Input::Enter, json!({}), vec![sel]);
    let r = Settings::step(&e).unwrap();
    assert_eq!(meshes(&r).len(), 15);
}

#[test]
fn channel_borders_run_both_sides() {
    let e = event(CHANNEL_BORDER, Input::Enter, json!({"cbc_offset": 0.2}), line_of_stones(4, 1.5, 0.1));
    let r = Settings::step(&e).unwrap();
    assert_eq!(r.create.len(), 2);
    let Geo::Nurbs { points, .. } = &r.create[0] else { panic!("{:?}", r.create[0]) };
    assert!((points[0][1].abs() - 0.95).abs() < 1e-6, "{:?}", points[0]);
}

#[test]
fn head_prongs_hug_the_pavilion_and_end_in_the_base_ring() {
    let g = selected_gems_for_test(6.5);
    let p = HeadParams { count: 4, angle: 45.0, prong: 0.14, height: 0.15, depth: None, taper: 0.55, rails: 2, rail: 0.10 };
    let (_, bottom) = g.gem.top_bottom();
    let path = head_prong_path(&g, &p, 45f64.to_radians());
    assert_eq!(path.len(), 4, "a 6.5 mm stone keeps the girdle point: {path:?}");
    // Down past the culet, in under the stone.
    assert!(path[3][2] < bottom, "prong foot {:?} above culet {bottom}", path[3]);
    // Halfway down the pavilion the prong stays close to the stone (within a prong width).
    let r = |q: Vec3| (q[0] * q[0] + q[1] * q[1]).sqrt();
    let pavilion = 3.25 * (1.0 - path[2][2] / bottom);
    let pd = 0.14 * 6.5;
    assert!(r(path[2]) - pavilion < pd, "mid {:?} pavilion radius {pavilion}", path[2]);
    // The lowest gallery ring passes through the prong feet.
    let ring = head_rail_ring(&g, &p, p.rails - 1);
    assert!((ring[0][2] - path[3][2]).abs() < 1e-9);
    let near = ring.iter().map(|q| ((q[0] - path[3][0]).powi(2) + (q[1] - path[3][1]).powi(2)).sqrt()).fold(f64::INFINITY, f64::min);
    assert!(near < pd, "foot {:?} off the base ring by {near}", path[3]);
    let parts = exact_head_for(&g, &p).expect("exact head");
    assert_eq!(parts.len(), 6);
}

fn selected_gems_for_test(size: f64) -> PlacedGem {
    let e = event(HEAD, Input::Enter, json!({}), vec![stone("a", size, [0.0; 3])]);
    PlacedGem::from_selected(&e.selection[0], [0.0, 0.0, 1.0]).unwrap()
}
