// SPDX-License-Identifier: LGPL-2.1-or-later
//! Exact bodies that the Tools and Transform add-ons send (Profile End Cap, a bent solid)
//! become sewn closed solids in the B-Rep kernel, not meshes.
#![cfg(feature = "occt-brep")]
use om9_addon_abi::session::{Geo, Vec3};
use om9_app::session::check_addon_geometry;
    /// Exact solids that Tools and Transform add-ons send (an end cap, a bent box) sew into
    /// one closed solid in the kernel.
#[test]
fn add_on_exact_solids_sew_into_closed_solids() {
        let circle = Geo::Circle { center: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], radius: 2.0 };
        let cap = om9_addon_geom::exact::end_cap(&circle, [0.0; 3], [0.0, 0.0, 1.0], 1.5).unwrap();
        let g = check_addon_geometry(&cap).expect("end cap of a circle sews into a solid");
        assert!(g.contains("Brep"), "{g}");
        let d = om9_addon_geom::interpolate(
            &(0..=16).map(|k| { let a = std::f64::consts::PI * k as f64 / 16.0; [2.0 * a.cos(), 1.0 * a.sin(), 0.0] }).collect::<Vec<_>>(), 3, false).unwrap();
        let base = om9_addon_geom::interpolate(&[[-2.0, 0.0, 0.0], [-0.5, 0.0, 0.0], [0.5, 0.0, 0.0], [2.0, 0.0, 0.0]], 3, false).unwrap();
        let d = om9_addon_geom::deform::join_cubic(&[d, base]).unwrap();
        let cap = om9_addon_geom::exact::end_cap(&d, [0.0, 0.42, 0.0], [0.0, 0.0, 1.0], 1.0).unwrap();
        check_addon_geometry(&cap).expect("end cap of a D profile sews into a solid");
        // A box bent 180 degrees stays one closed solid.
        let quad = |a: Vec3, b: Vec3, c: Vec3, d: Vec3| Geo::Surface {
            degree: [1, 1], size: [2, 2], points: vec![a, d, b, c], weights: Vec::new(),
            knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
        };
        let p = |x: f64, y: f64, z: f64| [x, y, z];
        let (x0, x1, y0, y1, z0, z1) = (0.0, 20.0, 0.0, 4.0, 0.0, 2.0);
        let boxed = Geo::Brep { faces: vec![
            quad(p(x0,y0,z0), p(x1,y0,z0), p(x1,y1,z0), p(x0,y1,z0)),
            quad(p(x0,y0,z1), p(x0,y1,z1), p(x1,y1,z1), p(x1,y0,z1)),
            quad(p(x0,y0,z0), p(x0,y0,z1), p(x1,y0,z1), p(x1,y0,z0)),
            quad(p(x0,y1,z0), p(x1,y1,z0), p(x1,y1,z1), p(x0,y1,z1)),
            quad(p(x0,y0,z0), p(x0,y1,z0), p(x0,y1,z1), p(x0,y0,z1)),
            quad(p(x1,y0,z0), p(x1,y0,z1), p(x1,y1,z1), p(x1,y1,z0)),
        ], solid: true, display: None };
        let r0 = 20.0 / std::f64::consts::PI;
        let bend = |q: Vec3| -> Vec3 { let a = q[0] / r0; let r = r0 + q[2]; [r * a.sin(), q[1], r0 - r * a.cos()] };
        let bent = om9_addon_geom::deform::geo(&boxed, &bend, om9_addon_geom::deform::TOL).unwrap();
        check_addon_geometry(&bent).expect("bent box sews into a solid");
        // Surface Pullback: a round pocket in the top face stays one closed solid.
        let circle: Vec<Vec3> = (0..64).map(|k| { let a = std::f64::consts::TAU * k as f64 / 64.0; [10.0 + 1.5 * a.cos(), 2.0 + 1.5 * a.sin(), 2.0] }).collect();
        let pocketed = om9_addon_geom::pocket::pocket(&boxed, &circle, [0.0, 0.0, 1.0], 0.5, 0.001).unwrap();
        check_addon_geometry(&pocketed).expect("pocketed box sews into a solid");
        // And in the curved outside of the bent box.
        let ring: Vec<Vec3> = (0..64).map(|k| { let a = std::f64::consts::TAU * k as f64 / 64.0; bend([10.0 + 1.5 * a.cos(), 2.0 + 1.2 * a.sin(), 2.0]) }).collect();
        let pocketed = om9_addon_geom::pocket::pocket(&bent, &ring, [1.0, 0.0, 0.0], 0.4, 0.001).unwrap();
        check_addon_geometry(&pocketed).expect("pocket in a curved face sews into a solid");
        // Surface Pullback with Bevel Edge and Cap on a square: the body and the cap.
        let square = [[8.0, 0.5, 2.0], [12.0, 0.5, 2.0], [12.0, 3.5, 2.0], [8.0, 3.5, 2.0]];
        let pb = om9_addon_geom::pocket::pullback(&boxed, &square, [0.0, 0.0, 1.0], 0.6, Some(4.0), 0.001, 0.05).unwrap();
        check_addon_geometry(&pb.body).expect("bevelled pullback body sews into a solid");
        check_addon_geometry(&pb.cap).expect("pullback cap sews into a solid");
        let pb = om9_addon_geom::pocket::pullback(&bent, &ring, [1.0, 0.0, 0.0], 0.4, Some(3.0), 0.001, 0.05).unwrap();
        check_addon_geometry(&pb.body).expect("bevelled pullback on a curved face sews");
        check_addon_geometry(&pb.cap).expect("its cap sews");
    }

/// Exact metal parts and cutters of the Gem, Setting and Cutter menus sew into solids.
#[test]
fn setting_and_cutter_parts_sew_into_closed_solids() {
    use om9_addon_geom::solids::{self, Axes};
    let f = Axes::new([1.0, 2.0, 3.0], [0.3, 0.2, 1.0], [1.0, 0.0, 0.0]);
    check_addon_geometry(&solids::prong(&f, 0.4, -0.5, 2.0, 0.4).unwrap()).expect("domed prong");
    check_addon_geometry(&solids::prong(&f, 0.4, -0.5, 2.0, 0.0).unwrap()).expect("flat prong");
    check_addon_geometry(&solids::sphere([0.0; 3], 0.6).unwrap()).expect("bead");
    check_addon_geometry(&solids::torus(&f, 3.0, 0.3).unwrap()).expect("wire ring");
    check_addon_geometry(&solids::tube(&f, 2.5, 3.0, 0.0, 1.5).unwrap()).expect("bezel tube");
    check_addon_geometry(&solids::block(&f, 2.0, 1.0, -1.0, 1.0).unwrap()).expect("block cutter");
    // A round gem cutter profile: top cylinder, girdle, pavilion cone to a point.
    let cutter = solids::revolved_solid(&[[0.0, 2.0], [3.1, 2.0], [3.1, 0.0], [3.0, -0.1], [0.0, -2.6]], &f).unwrap();
    check_addon_geometry(&cutter).expect("round gem cutter");
    // A fancy (oval) cutter through stacked scaled outlines, and an emerald with corners.
    let oval: Vec<Vec3> = (0..64).map(|k| { let a = std::f64::consts::TAU * k as f64 / 64.0; [4.0 * a.cos(), 3.0 * a.sin(), 0.0] }).collect();
    let emerald: Vec<Vec3> = vec![[3.0, -1.5, 0.0], [3.5, -1.0, 0.0], [3.5, 1.0, 0.0], [3.0, 1.5, 0.0], [-3.0, 1.5, 0.0], [-3.5, 1.0, 0.0], [-3.5, -1.0, 0.0], [-3.0, -1.5, 0.0]];
    for outline in [oval, emerald] {
        let c = solids::outline_curve(&outline).unwrap();
        let o = [0.0; 3];
        let secs = vec![
            solids::scaled(&c, o, 1.02, [0.0, 0.0, 2.0]),
            solids::scaled(&c, o, 1.02, [0.0, 0.0, 0.0]),
            solids::scaled(&c, o, 1.0, [0.0, 0.0, -0.1]),
            solids::scaled(&c, o, 0.0, [0.0, 0.0, -2.5]),
        ];
        check_addon_geometry(&solids::stack(&secs, [0.0, 0.0, 1.0]).unwrap()).expect("fancy cutter");
    }
    // A halo frame round an oval: the band between two offset outlines.
    let ring = |a: f64, b: f64| -> Vec<Vec3> { (0..256).map(|k| { let t = std::f64::consts::TAU * k as f64 / 256.0; [a * t.cos(), b * t.sin(), 0.0] }).collect() };
    check_addon_geometry(&solids::band(&ring(5.2, 4.2), &ring(4.3, 3.3), [0.0, 0.0, -1.2]).unwrap()).expect("halo frame");
    // Head: a prong bending in to the base (ball tip, flat foot), a gallery rail.
    let path = [[3.0, 0.0, 1.0], [3.0, 0.0, 0.0], [1.6, 0.0, -3.0]];
    let rail = solids::rail_through(&path, false).unwrap();
    check_addon_geometry(&solids::pipe(&rail, 0.4, solids::End::Round, solids::End::Flat).unwrap()).expect("head prong");
    let gallery = solids::rail_through(&ring(2.6, 2.6), true).unwrap();
    check_addon_geometry(&solids::pipe(&gallery, 0.25, solids::End::Flat, solids::End::Flat).unwrap()).expect("gallery rail");
    let oval_rail = solids::rail_through(&ring(4.0, 3.0), true).unwrap();
    check_addon_geometry(&solids::pipe(&oval_rail, 0.25, solids::End::Flat, solids::End::Flat).unwrap()).expect("oval gallery rail");
    // Bezel cup round and oval: outer walls, inner walls with a seat, flat rims.
    for (a, b) in [(3.0, 3.0), (4.0, 3.0)] {
        let c = |k: f64, dk: f64, z: f64| solids::outline_curve(&ring(a * k + dk, b * k + dk).iter().map(|p| [p[0], p[1], z]).collect::<Vec<_>>()).unwrap();
        let outer = vec![c(1.0, 0.4, 0.3), c(1.0, 0.4, -2.0)];
        let inner = vec![c(1.0, 0.0, 0.3), c(1.0, 0.0, 0.0), c(0.92, 0.0, -0.36), c(0.92, 0.0, -2.0)];
        check_addon_geometry(&solids::cup(&outer, &inner, [0.0, 0.0, 1.0]).unwrap()).expect("bezel cup");
    }
    // Azure cutters: cone and square frustum.
    check_addon_geometry(&solids::frustum(&f, 0.5, -0.2, 0.9, -1.7, false).unwrap()).expect("round azure");
    check_addon_geometry(&solids::frustum(&f, 0.5, -0.2, 0.9, -1.7, true).unwrap()).expect("square azure");
    check_addon_geometry(&solids::tapered_prong(&f, 0.4, 0.5, -0.5, 2.0, 0.2).unwrap()).expect("tapered prong");
    // Channel cutters along a bending line of stones: box and V sections, open and closed.
    let line: Vec<Vec3> = (0..7).map(|i| { let a = 0.25 * i as f64; [10.0 * a.sin(), 10.0 - 10.0 * a.cos(), 0.0] }).collect();
    let section = |p: Vec3, i: usize, v: bool| -> Vec<Vec3> {
        let a = 0.25 * i as f64;
        let side = [a.sin(), -a.cos(), 0.0];
        let pts: Vec<[f64; 2]> = if v { vec![[0.8, 0.5], [0.0, -1.2], [-0.8, 0.5]] } else { vec![[0.8, 0.5], [0.8, -1.2], [-0.8, -1.2], [-0.8, 0.5]] };
        pts.iter().map(|q| [p[0] + side[0] * q[0], p[1] + side[1] * q[0], q[1]]).collect()
    };
    for v in [false, true] {
        let secs: Vec<Vec<Vec3>> = line.iter().enumerate().map(|(i, &p)| section(p, i, v)).collect();
        check_addon_geometry(&solids::rail_loft(&secs, false).unwrap()).expect("open channel cutter");
    }
    let around: Vec<Vec<Vec3>> = (0..24).map(|i| { let a = std::f64::consts::TAU * i as f64 / 24.0; let r = [9.0 * a.cos(), 9.0 * a.sin(), 0.0]; let s = [a.cos(), a.sin(), 0.0]; vec![[r[0] + 0.8 * s[0], r[1] + 0.8 * s[1], 0.5], [r[0] - 0.8 * s[0], r[1] - 0.8 * s[1], 0.5], [r[0] - 0.8 * s[0], r[1] - 0.8 * s[1], -1.2], [r[0] + 0.8 * s[0], r[1] + 0.8 * s[1], -1.2]] }).collect();
    check_addon_geometry(&solids::rail_loft(&around, true).unwrap()).expect("closed channel cutter");
}