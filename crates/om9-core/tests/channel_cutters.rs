// SPDX-License-Identifier: LGPL-2.1-or-later
//! Channel, micro prong and bright cutters on straight, curved and closed rows of stones.
use om9_core::{
    cutters::{
        brightcut::{self, BrightMode, BrightParams},
        channel::{self, ChannelEnd, ChannelExtType, ChannelParams},
        microprong::{self, MicroProngMode, MicroProngParams},
        row::RowStone,
        sweep,
    },
    gem::GemSpec,
    geometry::{Mesh, Transform},
};

fn stone(diameter: f64) -> GemSpec {
    GemSpec::round(diameter, diameter * 0.6).expect("stone")
}

/// Stones along X, `pitch` apart.
fn row(count: usize, pitch: f64) -> Vec<RowStone> {
    (0..count)
        .map(|i| (format!("G{i}"), stone(2.0), Transform::translation([i as f64 * pitch, 0.0, 0.0])))
        .collect()
}

/// Stones round a finger whose axis is Y.
fn finger(count: usize, degrees: f64, radius: f64) -> Vec<RowStone> {
    (0..count)
        .map(|i| {
            let (sin, cos) = (i as f64 * degrees).to_radians().sin_cos();
            let placement = Transform([
                [cos, 0.0, sin, radius * sin],
                [0.0, 1.0, 0.0, 0.0],
                [-sin, 0.0, cos, radius * cos],
                [0.0, 0.0, 0.0, 1.0],
            ]);
            (format!("G{i}"), stone(2.0), placement)
        })
        .collect()
}

fn volume(mesh: &Mesh) -> f64 {
    let report = om9_core::settings::inspect_solid(mesh).expect("solid");
    assert!(report.closed);
    assert!(report.volume_mm3 > 0.0);
    report.volume_mm3
}

fn bounds(mesh: &Mesh) -> ([f64; 3], [f64; 3]) {
    let mut out = ([f64::MAX; 3], [f64::MIN; 3]);
    for p in &mesh.vertices {
        for c in 0..3 {
            out.0[c] = out.0[c].min(p[c]);
            out.1[c] = out.1[c].max(p[c]);
        }
    }
    out
}

#[test]
fn a_straight_channel_leaves_a_ledge_of_five_percent() {
    let spec = stone(2.0);
    let params = ChannelParams { cap_a: ChannelEnd::Flat, extension_a_mm: 0.1, ..Default::default() };
    let built = channel::build_row(&row(4, 2.2), &params).unwrap();
    let (low, high) = bounds(&built.mesh);
    assert!((high[1] - 0.9).abs() < 1e-9 && (low[1] + 0.9).abs() < 1e-9);
    assert!((low[2] + spec.pavilion_depth_mm + spec.girdle_mm * 0.5).abs() < 1e-9);
    assert!((low[0] + 1.1).abs() < 1e-9 && (high[0] - 7.7).abs() < 1e-9);
    // A straight row of equal stones is a plain box.
    assert_eq!(built.mesh.vertices.len(), 8);
    volume(&built.mesh);
}

#[test]
fn a_channel_round_the_finger_follows_the_stones() {
    let half = channel::build_row(&finger(9, 13.0, 9.0), &ChannelParams::default()).unwrap();
    let spec = stone(2.0);
    let floor = 9.0 - spec.pavilion_depth_mm - spec.girdle_mm * 0.5;
    let nearest = half.mesh.vertices.iter().map(|p| p[0].hypot(p[2])).fold(f64::MAX, f64::min);
    assert!((nearest - floor).abs() < 0.01, "{nearest} {floor}");
    assert!(half.mesh.vertices.iter().all(|p| p[1].abs() < 0.901));
    volume(&half.mesh);

    let whole = channel::build_row(&finger(27, 360.0 / 27.0, 9.0), &ChannelParams::default()).unwrap();
    assert!(whole.closed);
    let top = 9.0 + spec.crown_height_mm + spec.girdle_mm * 0.5 + 0.2;
    let expected = std::f64::consts::PI * (top * top - floor * floor) * 1.8;
    assert!((volume(&whole.mesh) / expected - 1.0).abs() < 0.005);
}

#[test]
fn channel_ends_mirror_flip_and_carry_their_caps() {
    let stones = row(3, 2.2);
    let mut params = ChannelParams { extension_a_mm: 0.5, cap_length_a_mm: 0.0, ..Default::default() };
    let both = bounds(&channel::build_row(&stones, &params).unwrap().mesh);
    // Stone edge, extension, and a half round of half the width.
    assert!((both.0[0] + 1.0 + 0.5 + 0.9).abs() < 1e-9);
    assert!((both.1[0] - (4.4 + 1.0 + 0.5 + 0.9)).abs() < 1e-9);
    params.mirror = false;
    params.cap_b = ChannelEnd::Flat;
    params.extension_b_mm = 0.0;
    let plain = bounds(&channel::build_row(&stones, &params).unwrap().mesh);
    assert!((plain.0[0] + 2.4).abs() < 1e-9 && (plain.1[0] - 5.4).abs() < 1e-9);
    params.flip = true;
    let flipped = bounds(&channel::build_row(&stones, &params).unwrap().mesh);
    assert!((flipped.0[0] + 1.0).abs() < 1e-9 && (flipped.1[0] - 6.8).abs() < 1e-9);
    for cap in ChannelEnd::ALL {
        for kind in ChannelExtType::ALL {
            for stones in [row(1, 1.0), row(4, 2.2), finger(5, 13.0, 9.0)] {
                let params = ChannelParams {
                    cap_a: cap,
                    ext_type_a: kind,
                    cap_length_a_mm: 0.8,
                    cap_scale_a_percent: 60.0,
                    ..Default::default()
                };
                volume(&channel::build_row(&stones, &params).unwrap().mesh);
            }
        }
    }
}

#[test]
fn a_square_of_stones_gets_mitred_corners_when_asked() {
    let mut stones = Vec::new();
    for (i, [x, y]) in [
        [0.0, 0.0], [2.2, 0.0], [4.4, 0.0], [6.6, 0.0], [6.6, 2.2], [6.6, 4.4], [6.6, 6.6], [4.4, 6.6],
        [2.2, 6.6], [0.0, 6.6], [0.0, 4.4], [0.0, 2.2],
    ].into_iter().enumerate() {
        stones.push((format!("G{i}"), stone(2.0), Transform::translation([x, y, 0.0])));
    }
    let params = ChannelParams { corner_angle: 1.0, tweak_corners: true, ..Default::default() };
    let built = channel::build_row(&stones, &params).unwrap();
    assert!(built.closed);
    let (low, high) = bounds(&built.mesh);
    // The outer wall of the mitred square: half a channel outside the centres.
    assert!((low[0] + 0.9).abs() < 0.01 && (high[0] - 7.5).abs() < 0.01, "{low:?} {high:?}");
    let smooth = channel::build_row(&stones, &ChannelParams::default()).unwrap();
    volume(&smooth.mesh);
}

#[test]
fn a_channel_refuses_values_that_make_no_cutter() {
    let stones = row(3, 2.2);
    for params in [
        ChannelParams { width_percent: 0.0, ..Default::default() },
        ChannelParams { height_percent: f64::NAN, ..Default::default() },
        ChannelParams { corner_angle: 2.0, ..Default::default() },
        ChannelParams { extension_a_mm: -1.0, ..Default::default() },
    ] {
        assert!(channel::build_row(&stones, &params).is_err());
    }
    assert!(channel::build_row(&[], &ChannelParams::default()).is_err());
}

#[test]
fn micro_prongs_keep_their_width_between_the_cutters() {
    let stones = row(5, 2.2);
    let params = MicroProngParams { width_adjustment_mm: 0.4, height_mm: 0.7, middle_width_mm: 0.0, ..Default::default() };
    let built = microprong::build_row(&stones, &params).unwrap();
    assert_eq!(built.cutters.len(), 5);
    for pair in built.cutters.windows(2) {
        let (a, b) = (bounds(&pair[0]), bounds(&pair[1]));
        assert!((b.0[0] - a.1[0] - 0.4).abs() < 1e-9);
        assert!((a.0[2] + 0.7).abs() < 1e-9);
        assert!((a.1[1] - 1.5).abs() < 1e-9, "half a stone and the length");
    }
    built.cutters.iter().for_each(|m| { volume(m); });
    let middle = microprong::build_row(&stones, &MicroProngParams { mode: MicroProngMode::Middle, ..params }).unwrap();
    assert_eq!(middle.cutters.len(), 4);
    let (low, high) = bounds(&middle.cutters[0]);
    assert!(((low[0] + high[0]) * 0.5 - 1.1).abs() < 1e-9);
    assert!(microprong::build_row(&stones, &MicroProngParams { width_adjustment_mm: 2.5, ..params }).is_err());
}

#[test]
fn standard_micro_prongs_fit_a_bent_row() {
    // A row bent in its own plane: the ends of straight cutters meet on the inner side.
    let bent: Vec<RowStone> = (0..6)
        .map(|i| {
            let (sin, cos) = (i as f64 * 40f64.to_radians()).sin_cos();
            (format!("G{i}"), stone(2.0), Transform::translation([3.3 * cos, 3.3 * sin, 0.0]))
        })
        .collect();
    let gap = |mode| {
        let params = MicroProngParams { mode, middle_width_mm: 0.8, bend_mm: 0.3, ..Default::default() };
        let built = microprong::build_row(&bent, &params).unwrap();
        let (a, b) = (&built.cutters[2], &built.cutters[3]);
        volume(a);
        // Which side of the half way line the corners of a cutter reach.
        let (sin, cos) = 100f64.to_radians().sin_cos();
        let side = |m: &Mesh, way: f64| m.vertices.iter().map(|p| way * (p[1] * cos - p[0] * sin)).fold(f64::MIN, f64::max);
        -(side(a, 1.0) + side(b, -1.0))
    };
    assert!(gap(MicroProngMode::Standard) > 0.1);
    assert!(gap(MicroProngMode::Basic) < 0.0);
    volume(&microprong::build_row(&finger(27, 360.0 / 27.0, 9.0), &MicroProngParams::default()).unwrap().cutters[26]);
}

#[test]
fn the_bright_channel_is_a_trough_with_a_floor_at_the_girdle() {
    let params = BrightParams { taper_mm: 2.0, outside_mm: 0.1, height_mm: 0.2, spacing_mm: 0.0, ..Default::default() };
    let built = brightcut::build_channel(&row(4, 2.2), &params).unwrap();
    assert_eq!(built.bodies.len(), 1);
    let (low, high) = bounds(&built.bodies[0]);
    assert!(low[2].abs() < 1e-9);
    assert!((high[1] - 1.1 * (1.0 + high[2] / 2.0)).abs() < 1e-9);
    let split = brightcut::build_channel(&row(4, 2.2), &BrightParams { spacing_mm: 1.0, ..params }).unwrap();
    assert_eq!(split.bodies.len(), 2);
    split.bodies.iter().for_each(|m| { volume(m); });
    let ring = brightcut::build_channel(&finger(27, 360.0 / 27.0, 9.0), &params).unwrap();
    let nearest = ring.bodies[0].vertices.iter().map(|p| p[0].hypot(p[2])).fold(f64::MAX, f64::min);
    assert!((nearest - 9.0).abs() < 0.01);
    let wide = brightcut::build_channel(&row(4, 2.2), &BrightParams { start_mm: 0.5, mirror: false, ..params }).unwrap();
    assert!(volume(&wide.bodies[0]) > volume(&built.bodies[0]));
    assert!(brightcut::build_channel(&row(4, 2.2), &BrightParams { depth_mm: 3.0, ..params }).is_err());
}

#[test]
fn the_bright_cutter_is_one_block_square_to_its_stone() {
    let params = BrightParams { length_mm: 1.2, cut_angle_deg: 45.0, height_mm: 0.0, ..Default::default() };
    let spec = stone(2.0);
    let built = brightcut::build_single(&spec, &Transform::identity(), "G", &params).unwrap();
    let (low, high) = bounds(&built.bodies[0]);
    let top = spec.crown_height_mm + spec.girdle_mm * 0.5;
    assert!(low[2].abs() < 1e-9 && (high[2] - top).abs() < 1e-9);
    assert!((high[0] - 1.2 - top).abs() < 1e-9);
    let deep = brightcut::build_single(&spec, &Transform::identity(), "G", &BrightParams { depth_mm: 0.5, ..params }).unwrap();
    assert!(volume(&deep.bodies[0]) > volume(&built.bodies[0]));
    assert!(brightcut::build_single(&spec, &Transform::identity(), "G", &BrightParams { depth_mm: 1.5, ..params }).is_err());
}

/// The numbers read from Matrix 9 on 2 mm stones.
#[test]
fn the_cutters_start_with_the_values_of_matrix() {
    let c = ChannelParams::default();
    assert_eq!((c.width_percent, c.height_percent, c.extension_a_mm, c.cap_length_a_mm), (90.0, 100.0, 0.0, 1.1));
    let built = bounds(&channel::build_row(&row(4, 2.2), &c).unwrap().mesh);
    assert!((built.0[0] + 1.0 + 1.1).abs() < 1e-9, "the round cap begins at the edge of the stone");
    let m = MicroProngParams::for_row(&[stone(2.0)]).unwrap();
    assert_eq!((m.middle_width_mm, m.width_adjustment_mm, m.height_mm, m.length_mm), (1.0, 0.5, 1.0, 0.5));
    for d in [0.8, 1.0, 1.5, 3.4, 6.0] {
        let stones: Vec<RowStone> = (0..4)
            .map(|i| (format!("G{i}"), stone(d), Transform::translation([f64::from(i) * d * 1.05, 0.0, 0.0])))
            .collect();
        let m = MicroProngParams::for_row(&[stone(d)]).unwrap();
        for mode in MicroProngMode::ALL {
            microprong::build_row(&stones, &MicroProngParams { mode, ..m }).unwrap().cutters.iter().for_each(|m| { volume(m); });
        }
        volume(&channel::build_row(&stones, &c).unwrap().mesh);
        if d > 2.0 { assert_eq!((m.middle_width_mm, m.width_adjustment_mm, m.height_mm), (1.0, 0.5, 1.0)); }
        let b = BrightParams::for_gem(&stone(d), BrightMode::Channel).unwrap();
        assert_eq!((b.cut_angle_deg, b.taper_mm, b.height_mm, b.outside_mm, b.spacing_mm), (72.5, 3.5, 0.7, 0.4, 0.1));
        brightcut::build_channel(&stones, &b).unwrap().bodies.iter().for_each(|m| { volume(m); });
        let b = BrightParams::for_gem(&stone(d), BrightMode::Single).unwrap();
        assert!(b.height_mm == 1.5 && (b.length_mm - 0.6 * d).abs() < 0.006);
        volume(&brightcut::build_single(&stone(d), &Transform::identity(), "G", &b).unwrap().bodies[0]);
    }
    // The depth, length and scale seen in Matrix only fit walls measured from the girdle plane.
    let deep = BrightParams { depth_mm: 1.6, height_mm: 1.5, length_mm: 1.2, scale_2d_percent: 120.0, ..Default::default() };
    volume(&brightcut::build_single(&stone(2.0), &Transform::identity(), "G", &deep).unwrap().bodies[0]);
}

#[test]
fn the_sweep_helper_refuses_a_degenerate_section() {
    assert!(sweep(&[vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]], vec![[0.0, 0.0, 1.0], [1.0, 0.0, 1.0]]]).is_err());
    assert!(sweep(&[vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]]).is_err());
}

#[test]
fn the_cutters_have_a_smooth_exact_form() {
    use om9_core::smooth_solid::smooth_faces;
    let bent = finger(9, 13.0, 9.0);
    for params in [
        MicroProngParams::default(),
        MicroProngParams { middle_width_mm: 0.0, ..Default::default() },
        MicroProngParams { middle_width_mm: 0.0, bend_mm: 0.2, ..Default::default() },
        MicroProngParams { middle_width_mm: 0.8, bend_mm: 0.2, mode: MicroProngMode::Basic, ..Default::default() },
        MicroProngParams { mode: MicroProngMode::Middle, middle_width_mm: 0.8, bend_mm: 0.2, ..Default::default() },
    ] {
        for mesh in microprong::build_row(&bent, &params).unwrap().cutters {
            let faces = smooth_faces(&mesh).map(|f| f.len());
            assert!(faces.as_ref().is_ok_and(|n| *n <= 12), "{faces:?} {params:?}");
            // The command keeps its cutters as triangles.
            let faces = smooth_faces(&om9_core::settings::triangulate_mesh(&mesh).unwrap()).map(|f| f.len());
            assert!(faces.as_ref().is_ok_and(|n| *n <= 12), "triangles: {faces:?} {params:?}");
        }
    }
}
