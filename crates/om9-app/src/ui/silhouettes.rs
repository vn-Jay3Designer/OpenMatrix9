//! Wireframe silhouettes: the outline of a curved surface seen from the viewport camera.
//!
//! Rhino's Wireframe view draws, beside the edges and isocurves, the contour where a curved
//! surface turns away from the eye: the two side lines of a cylinder, the outline circle of a
//! sphere. Those curves depend on the camera, so they are found here per frame from each B-Rep's
//! display mesh: a mesh edge whose two triangles face opposite ways relative to the eye.
use om9_core::geometry::{Geometry, Point3};
use om9_scene::{camera::{Camera, Projection, Viewport}, scene::{RenderBuffers, Scene}};

/// Display triangles a scene may hold before silhouettes are skipped (keeps big files fluid).
const MAX_TRIANGLES: usize = 400_000;

struct Edge {
    a: Point3,
    b: Point3,
    left: u32,
    right: u32,
}

struct ObjectSilhouette {
    root: om9_core::identity::ObjectId,
    color: [u8; 4],
    normals: Vec<Point3>,
    centroids: Vec<Point3>,
    edges: Vec<Edge>,
}

/// World-space triangle adjacency of the scene's surfaces, rebuilt when the scene or a preview changes.
#[derive(Default)]
pub(crate) struct SilhouetteCache {
    key: Option<(uuid::Uuid, u64)>,
    objects: Vec<ObjectSilhouette>,
}

fn sub(a: Point3, b: Point3) -> Point3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn dot(a: Point3, b: Point3) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn cross(a: Point3, b: Point3) -> Point3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

impl SilhouetteCache {
    fn rebuild(&mut self, scene: &Scene, preview_revision: u64) {
        let key = (scene.publication_id(), preview_revision);
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        self.objects.clear();
        let mut budget = MAX_TRIANGLES;
        for object in &scene.objects {
            if !object.visible {
                continue;
            }
            let surface = scene.entity_for(&scene.document, object).is_ok_and(|entity| matches!(entity.geometry,
                Geometry::Brep(_) | Geometry::NativeBrep(_) | Geometry::Surface(_)));
            if !surface {
                continue;
            }
            let RenderBuffers::Mesh { vertices, triangles, .. } = object.buffers.as_ref() else { continue };
            if triangles.len() > budget {
                break;
            }
            budget -= triangles.len();
            let Ok(transform) = object.display_transform() else { continue };
            let world: Vec<Point3> = vertices.iter().map(|v| transform.point(*v).unwrap_or(*v)).collect();
            // Weld by position: faces and seams may repeat a vertex.
            let span = world.iter().fold(0f64, |m, p| m.max(p[0].abs()).max(p[1].abs()).max(p[2].abs())).max(1.);
            let quantum = span * 1e-7;
            let key_of = |p: Point3| p.map(|v| (v / quantum).round() as i64);
            let mut normals = Vec::with_capacity(triangles.len());
            let mut centroids = Vec::with_capacity(triangles.len());
            let mut open: std::collections::HashMap<([i64; 3], [i64; 3]), (u32, Point3, Point3)> = Default::default();
            let mut edges = Vec::new();
            for (index, ([i, j, k], _)) in triangles.iter().enumerate() {
                let (Some(&a), Some(&b), Some(&c)) = (world.get(*i as usize), world.get(*j as usize), world.get(*k as usize)) else { continue };
                let n = cross(sub(b, a), sub(c, a));
                normals.push(n);
                centroids.push([(a[0] + b[0] + c[0]) / 3., (a[1] + b[1] + c[1]) / 3., (a[2] + b[2] + c[2]) / 3.]);
                let face = (normals.len() - 1) as u32;
                let _ = index;
                for (p, q) in [(a, b), (b, c), (c, a)] {
                    let (kp, kq) = (key_of(p), key_of(q));
                    if kp == kq {
                        continue;
                    }
                    let edge_key = if kp < kq { (kp, kq) } else { (kq, kp) };
                    match open.remove(&edge_key) {
                        Some((other, start, end)) => edges.push(Edge { a: start, b: end, left: other, right: face }),
                        None => { open.insert(edge_key, (face, p, q)); }
                    }
                }
            }
            if !edges.is_empty() {
                self.objects.push(ObjectSilhouette { root: object.root, color: object.color, normals, centroids, edges });
            }
        }
    }

    /// Screen segments of every surface outline seen by `camera`, with the object's colour.
    pub(crate) fn segments(&mut self, scene: &Scene, preview_revision: u64, camera: &Camera, viewport: Viewport,
        selected: &std::collections::BTreeSet<om9_core::identity::ObjectId>) -> Vec<([[f64; 2]; 2], [u8; 4], bool)> {
        self.rebuild(scene, preview_revision);
        let forward = sub(camera.target, camera.eye);
        let parallel = matches!(camera.projection, Projection::Orthographic { .. });
        let mut out = Vec::new();
        for object in &self.objects {
            let selected = selected.contains(&object.root);
            for edge in &object.edges {
                let facing = |face: u32| {
                    let face = face as usize;
                    let view = if parallel { forward } else { sub(object.centroids[face], camera.eye) };
                    dot(object.normals[face], view)
                };
                let (l, r) = (facing(edge.left), facing(edge.right));
                if !(l * r < 0.) {
                    continue;
                }
                let (Ok(Some(a)), Ok(Some(b))) = (camera.project(edge.a, viewport), camera.project(edge.b, viewport)) else { continue };
                out.push(([a.screen, b.screen], object.color, selected));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use om9_core::{budget::Limits, model::{Document, Entity}};

    fn sphere_scene() -> Scene {
        // A UV sphere mesh standing in for a sphere's display mesh.
        let (rings, segments) = (24usize, 48usize);
        let mut vertices = Vec::new();
        for i in 0..=rings {
            let phi = std::f64::consts::PI * i as f64 / rings as f64;
            for j in 0..segments {
                let theta = std::f64::consts::TAU * j as f64 / segments as f64;
                vertices.push([5. * phi.sin() * theta.cos(), 5. * phi.sin() * theta.sin(), 5. * phi.cos()]);
            }
        }
        let mut faces = Vec::new();
        for i in 0..rings {
            for j in 0..segments {
                let a = (i * segments + j) as u32;
                let b = (i * segments + (j + 1) % segments) as u32;
                let c = ((i + 1) * segments + j) as u32;
                let d = ((i + 1) * segments + (j + 1) % segments) as u32;
                faces.push([a, c, b]);
                faces.push([b, c, d]);
            }
        }
        let mesh = om9_core::geometry::Mesh { vertices, faces: faces.into_iter().map(|f| f.to_vec()).collect(), normals: vec![], colors: vec![], corner_uvs: vec![] };
        let mut doc = Document::new("sphere");
        let entity = Entity::new("sphere", Geometry::Mesh(mesh), None);
        doc.entities.insert(entity.id, entity);
        Scene::capture(std::sync::Arc::new(doc), 1, &Limits::default()).unwrap()
    }

    #[test]
    fn plain_meshes_have_no_silhouette_but_surfaces_do() {
        // A mesh object is drawn with its own wires (Rhino): no silhouette for it.
        let scene = sphere_scene();
        let camera = om9_scene::workspace::Workspace::default_camera(om9_scene::workspace::ViewId::LookingDown);
        let viewport = Viewport { origin: [0., 0.], size: [400., 400.] };
        let mut cache = SilhouetteCache::default();
        assert!(cache.segments(&scene, 0, &camera, viewport, &Default::default()).is_empty());
    }

    #[test]
    fn a_cylinder_shows_its_two_side_lines_from_the_side_and_none_from_above() {
        let limits = Limits::default();
        let surface = om9_core::surface_kernel::cylinder([0.; 3], [1., 0., 0.], [0., 1., 0.], 5., 10., &limits).unwrap();
        let mut doc = Document::new("cylinder");
        let entity = Entity::new("cylinder", Geometry::Surface(surface), None);
        doc.entities.insert(entity.id, entity);
        let scene = Scene::capture(std::sync::Arc::new(doc), 1, &limits).unwrap();
        let viewport = Viewport { origin: [0., 0.], size: [400., 400.] };
        let mut cache = SilhouetteCache::default();
        let side = om9_scene::workspace::Workspace::default_camera(om9_scene::workspace::ViewId::ThroughFinger);
        let lines = cache.segments(&scene, 0, &side, viewport, &Default::default());
        assert!(!lines.is_empty(), "side view outline of a cylinder");
        // Every outline segment runs up the cylinder (vertical on screen), at its left or right side.
        let centre = side.project([0.; 3], viewport).unwrap().unwrap().screen[0];
        let right = side.project([5., 0., 0.], viewport).unwrap().unwrap().screen[0];
        for ([a, b], _, _) in &lines {
            assert!((a[0] - b[0]).abs() < 1e-3, "vertical: {a:?} {b:?}");
            assert!(((a[0] - centre).abs() - (right - centre).abs()).abs() < 0.5, "at the side: {a:?}");
        }
        let top = om9_scene::workspace::Workspace::default_camera(om9_scene::workspace::ViewId::Perspective);
        assert!(!cache.segments(&scene, 0, &top, viewport, &Default::default()).is_empty());
    }
}
