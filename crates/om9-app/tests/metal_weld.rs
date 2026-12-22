// SPDX-License-Identifier: LGPL-2.1-or-later
//! Metal Weights weld: overlapping bodies count shared metal once, bodies that share faces or
//! edges weld without nudging, and the result is checked by an independent ray cast.
#![cfg(feature = "occt-brep")]

use om9_app::session::{Controller, metal_weld::{WeldMethod, WeldStatus, weld}};
use om9_core::{
    brep::Brep,
    budget::{Limits, Usage, memory::MemoryClass},
    geometry::{Geometry, Transform},
    identity::ObjectId,
    model::{Document, Entity},
    transaction::Cancellation,
};
use om9_kernel::creation::{self, Primitive};

fn add(controller: &mut Controller, label: &str, brep: Brep, placement: Transform) -> ObjectId {
    add_with(controller, label, brep, placement, false)
}

fn add_with(controller: &mut Controller, label: &str, brep: Brep, placement: Transform, cutter: bool) -> ObjectId {
    let limits = Limits::default();
    let bytes = brep.storage_usage(&limits).unwrap().bytes;
    let mut reservation = controller.coordinator().reserve_external_memory(MemoryClass::Kernel, bytes, None).unwrap();
    reservation.set_allocated_bytes(bytes).unwrap();
    let source = controller.coordinator().register_reserved_brep_candidate(brep, &mut reservation, Usage::default()).unwrap();
    let mut entity = Entity::new(label, Geometry::Brep(source), None);
    entity.placement = placement;
    if cutter {
        entity.extensions.insert(om9_core::model::CUTTER_EXTENSION_SLOT.into(),
            om9_core::model::Extension::new(1, r#"{"kind":"seat"}"#).unwrap());
    }
    let id = entity.id;
    controller.commit_entity_reserved_brep("fixture", "fixture", entity, &mut reservation).unwrap();
    id
}

fn solid(primitive: Primitive) -> Brep {
    creation::primitive(primitive, creation::DEFAULT_DEFLECTION_MM, &Limits::default()).unwrap()
}

fn cube(size: f64) -> Brep { solid(Primitive::Box { x_mm: size, y_mm: size, z_mm: size }) }

fn welded(controller: &Controller, ids: &[ObjectId]) -> om9_app::session::metal_weld::WeldReport {
    let report = weld(controller.document(), ids, &Limits::default(), &Cancellation::default()).unwrap();
    eprintln!("{:?} {:?} union {:.4} sum {:.4} check {:?} in {} ms", report.method, report.status,
        report.union_mm3, report.sum_mm3, report.check_mm3, report.elapsed_ms);
    report
}

fn close(actual: f64, expected: f64, relative: f64) {
    assert!(((actual - expected) / expected).abs() <= relative, "expected {expected}, got {actual}");
}

#[test]
fn a_20mm_cube_alone_is_8000_mm3() {
    let mut c = Controller::new(Document::new("weld"), Limits::default()).unwrap();
    let id = add(&mut c, "cube", cube(20.0), Transform::identity());
    let r = welded(&c, &[id]);
    assert_eq!(r.method, WeldMethod::Single);
    close(r.union_mm3, 8000.0, 1e-9);
}

#[test]
fn half_overlapping_cubes_count_the_shared_metal_once() {
    let mut c = Controller::new(Document::new("weld"), Limits::default()).unwrap();
    let a = add(&mut c, "a", cube(4.0), Transform::identity());
    let b = add(&mut c, "b", cube(4.0), Transform::translation([2.0, 0.0, 0.0]));
    let r = welded(&c, &[a, b]);
    assert!(matches!(r.method, WeldMethod::Occt { .. }), "{:?} {:?}", r.method, r.fuse_error);
    assert_eq!(r.status, WeldStatus::Verified);
    close(r.union_mm3, 96.0, 1e-6);
    close(r.overlap_mm3(), 32.0, 1e-5);
    close(r.share_of(a) + r.share_of(b), r.union_mm3, 1e-9);
    close(r.share_of(a), 48.0, 1e-3);
}

#[test]
fn bodies_sharing_faces_and_edges_weld_without_nudging() {
    let mut c = Controller::new(Document::new("weld"), Limits::default()).unwrap();
    let a = add(&mut c, "a", cube(4.0), Transform::identity());
    let b = add(&mut c, "face", cube(4.0), Transform::translation([4.0, 0.0, 0.0]));
    let e = add(&mut c, "edge", cube(4.0), Transform::translation([8.0, 4.0, 0.0]));
    let r = welded(&c, &[a, b, e]);
    assert_eq!(r.status, WeldStatus::Verified);
    close(r.union_mm3, 192.0, 1e-9);
}

#[test]
fn a_body_inside_another_on_shared_faces_counts_once() {
    // The classic Boolean trap: a block flush with three faces of a bigger block.
    let mut c = Controller::new(Document::new("weld"), Limits::default()).unwrap();
    let big = add(&mut c, "big", cube(4.0), Transform::identity());
    let small = add(&mut c, "flush", solid(Primitive::Box { x_mm: 2.0, y_mm: 2.0, z_mm: 4.0 }), Transform::identity());
    let r = welded(&c, &[big, small]);
    assert_eq!(r.status, WeldStatus::Verified, "{:?} {:?}", r.method, r.fuse_error);
    close(r.union_mm3, 64.0, 1e-6);
    close(r.overlap_mm3(), 16.0, 1e-5);
}

#[test]
fn a_prong_sunk_into_a_band_is_verified_on_curved_surfaces() {
    let mut c = Controller::new(Document::new("weld"), Limits::default()).unwrap();
    let band = add(&mut c, "band", solid(Primitive::Torus { ring_radius_mm: 9.0, tube_radius_mm: 1.2 }), Transform::identity());
    let prong = add(&mut c, "prong", solid(Primitive::Cylinder { radius_mm: 0.6, height_mm: 6.0 }),
        Transform::translation([9.0, 0.0, -1.0]));
    let r = welded(&c, &[band, prong]);
    assert!(r.overlap_mm3() > 0.5);
    assert!(r.union_mm3 < r.sum_mm3);
    assert_eq!(r.status, WeldStatus::Verified, "{:?} check {:?} {:?}", r.method, r.check_relative(), r.fuse_error);
    assert!(r.elapsed_ms < 20_000);
}

#[test]
fn a_ring_with_six_prongs_and_a_bezel_welds_in_reasonable_time() {
    let mut c = Controller::new(Document::new("weld"), Limits::default()).unwrap();
    let mut ids = vec![add(&mut c, "band", solid(Primitive::Torus { ring_radius_mm: 9.0, tube_radius_mm: 1.2 }), Transform::identity())];
    ids.push(add(&mut c, "bezel", solid(Primitive::Cylinder { radius_mm: 3.2, height_mm: 2.0 }), Transform::translation([0.0, 0.0, 9.6])));
    for i in 0..6 {
        let a = i as f64 * std::f64::consts::TAU / 6.0;
        ids.push(add(&mut c, &format!("prong {i}"), solid(Primitive::Cylinder { radius_mm: 0.45, height_mm: 4.0 }),
            Transform::translation([3.0 * a.cos(), 3.0 * a.sin(), 8.4])));
    }
    // Rotate nothing: the bezel sits on top of the band, prongs sink into band and bezel.
    let r = welded(&c, &ids);
    assert!(r.overlap_mm3() > 0.0);
    assert_eq!(r.status, WeldStatus::Verified, "{:?} {:?} {:?}", r.method, r.check_relative(), r.fuse_error);
    let triangles: usize = r.meshes.iter().map(|(_, m)| m.triangles.len()).sum();
    eprintln!("ring: {} parts, {triangles} check triangles, {} ms", r.parts.len(), r.elapsed_ms);
}

#[test]
fn stone_seat_cutters_are_taken_out_of_the_metal_and_never_weighed() {
    let mut c = Controller::new(Document::new("weld"), Limits::default()).unwrap();
    let a = add(&mut c, "a", cube(4.0), Transform::identity());
    let b = add(&mut c, "b", cube(4.0), Transform::translation([2.0, 0.0, 0.0]));
    // A 2 mm seat in the top of the overlap, standing 1 mm proud.
    let seat = add_with(&mut c, "seat", cube(2.0), Transform::translation([2.0, 1.0, 3.0]), true);
    let r = om9_app::session::metal_weld::weld_minus(c.document(), &[a, b], &[seat], &Limits::default(), &Cancellation::default()).unwrap();
    eprintln!("minus: union {:.4} removed {:.4} in {} ms", r.union_mm3, r.removed_mm3, r.elapsed_ms);
    assert_eq!(r.cutters, 1);
    close(r.removed_mm3, 4.0, 2e-3);
    close(r.union_mm3, 92.0, 1e-4);
    close(r.share_of(a) + r.share_of(b), r.union_mm3, 1e-9);

    // Through the command: the cutter in the selection is subtracted, never weighed as metal.
    c.select_objects(&[a, b, seat]).unwrap();
    c.metal_registry_mut().insert(om9_core::metal_weight::MetalMaterial::test_only("ten", 10., "fixture").unwrap()).unwrap();
    let report = c.calculate_metal_weights(Some("ten")).unwrap();
    close(report.volume_mm3, 92.0, 1e-4);
    assert_eq!(report.parts.len(), 2);
    assert_eq!(c.metal_selection_summary().cutters, 1);
    c.set_metal_subtract_seats(false);
    let report = c.calculate_metal_weights(Some("ten")).unwrap();
    close(report.volume_mm3, 96.0, 1e-6);
}
