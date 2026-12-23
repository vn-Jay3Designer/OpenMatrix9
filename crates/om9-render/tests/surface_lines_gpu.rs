// SPDX-License-Identifier: LGPL-2.1-or-later
//! The edges and isocurves of a shaded solid are whole lines, and those behind it stay hidden.
use om9_render::{Camera, MeshData, Projection, normals, overlay::{MESH_STROKE, OverlayBatch, SURFACE_STROKE}, scene::SceneBatch};

const SIZE: u32 = 512;
const RADIUS: f64 = 2.;

fn tube() -> MeshData {
    // Chords of a 2 mm tube at about 0.02 mm, as the display meshes have.
    let sides = 24u32;
    let (mut positions, mut faces) = (Vec::new(), Vec::new());
    for i in 0..sides {
        let (sin, cos) = (std::f64::consts::TAU * f64::from(i) / f64::from(sides)).sin_cos();
        for y in [-8f32, 8.] { positions.push([(RADIUS * cos) as f32, y, (RADIUS * sin) as f32]); }
        let (a, b) = (2 * i, 2 * ((i + 1) % sides));
        faces.extend([([a, a + 1, b], 0), ([b, a + 1, b + 1], 0)]);
    }
    normals::smooth_faces(positions, &faces)
}

/// Red pixels of a frame with the tube, if any, and `lines` over it.
fn red(device: &wgpu::Device, queue: &wgpu::Queue, camera: Camera, solid: bool, lines: &[[[f64; 3]; 2]]) -> usize {
    red_over(device, queue, camera, solid.then(tube).as_ref(), lines, SURFACE_STROKE)
}

fn red_over(device: &wgpu::Device, queue: &wgpu::Queue, camera: Camera, solid: Option<&MeshData>, lines: &[[[f64; 3]; 2]], stroke: f32) -> usize {
    let texture = |format, usage| device.create_texture(&wgpu::TextureDescriptor {
        label: None, size: wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 }, mip_level_count: 1,
        sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[] });
    let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
    let colour = texture(wgpu::TextureFormat::Rgba8Unorm, attachment | wgpu::TextureUsages::COPY_SRC);
    let depth = texture(wgpu::TextureFormat::Depth32Float, attachment);
    let (colour_view, depth_view) = (colour.create_view(&Default::default()), depth.create_view(&Default::default()));
    let mut scene = SceneBatch::new(device.clone(), queue.clone());
    let mut model = [[0.; 4]; 4];
    for (i, row) in model.iter_mut().enumerate() { row[i] = 1.; }
    // Without the solid a far away one only clears the frame.
    if solid.is_none() { model[2][3] = -1e4; }
    scene.add_mesh(solid.unwrap_or(&tube()), model, [0., 0.6, 0., 1.]);
    scene.render_into(&colour_view, &depth_view, camera, SIZE, SIZE).unwrap();
    let mut overlay = OverlayBatch::new(device.clone(), queue.clone());
    for [a, b] in lines { overlay.wire(*a, *b, [1., 0., 0., stroke]); }
    overlay.set_strokes([1., 1., 1.]);
    overlay.upload();
    overlay.render(&colour_view, &depth_view, camera, SIZE, SIZE);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(colour.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer,
        layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE * 4), rows_per_image: Some(SIZE) } }, colour.size());
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buffer.slice(..).get_mapped_range().unwrap();
    data.chunks_exact(4).filter(|p| p[0] > 200 && p[1] < 50).count()
}

#[test]
fn lines_on_a_bent_surface_are_whole_and_lines_behind_it_are_hidden() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("GPU adapter required for this validation");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(), ..Default::default() })).unwrap();
    // Seven isocurves along the tube, up to 60° from its top, and an arc around it.
    let at = |degrees: f64, y: f64| { let (sin, cos) = degrees.to_radians().sin_cos(); [RADIUS * sin, y, RADIUS * cos] };
    let mut front: Vec<_> = (-3..=3).map(|i| [at(f64::from(i) * 19., -7.), at(f64::from(i) * 19., 7.)]).collect();
    front.extend((-40..40).map(|i| [at(f64::from(i) * 1.5, 1.), at(f64::from(i + 1) * 1.5, 1.)]));
    let behind: Vec<_> = front.iter().map(|line| line.map(|p| [p[0], p[1], -p[2]])).collect();
    for (projection, near) in [
        (Projection::Perspective { vertical_fov_rad: 0.8 }, 0.01),
        (Projection::Orthographic { vertical_span: 18. }, -5000.),
    ] {
        for distance in [8., 25., 60.] {
            let camera = Camera { eye: [0., -0.2 * distance, distance], target: [0.; 3], up: [0., 1., 0.], projection, near, far: 10000. };
            let bare = red(&device, &queue, camera, false, &front);
            let shaded = red(&device, &queue, camera, true, &front);
            assert!(bare > 100, "{bare}");
            assert!(shaded * 100 >= bare * 99, "{projection:?} at {distance} mm: {shaded} of {bare} line pixels");
            assert_eq!(red(&device, &queue, camera, true, &behind), 0, "{projection:?} at {distance} mm");
        }
    }
}

/// Lines show through a body in front of them only when it is as close as the lift.
#[test]
fn lines_end_where_they_dive_under_another_body() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("GPU adapter required for this validation");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(), ..Default::default() })).unwrap();
    let plate = normals::smooth_faces(vec![[-50., -50., 0.], [50., -50., 0.], [50., 50., 0.], [-50., 50., 0.]],
        &[([0, 1, 2], 0), ([0, 2, 3], 0)]);
    // A coarse ball and the edges of its triangles' quads, upper half.
    let (around, down) = (24u32, 12u32);
    let at = |i: u32, j: u32| {
        let (a, b) = (std::f64::consts::TAU * f64::from(i % around) / f64::from(around), std::f64::consts::PI * f64::from(j) / f64::from(down));
        [2. * a.cos() * b.sin(), 2. * a.sin() * b.sin(), 2. * b.cos()]
    };
    let (mut positions, mut faces, mut own) = (Vec::new(), Vec::new(), Vec::new());
    for j in 0..=down { for i in 0..around { positions.push(at(i, j).map(|v| v as f32)); } }
    for j in 0..down { for i in 0..around {
        let next = (i + 1) % around;
        let [a, b, c, d] = [j * around + i, j * around + next, (j + 1) * around + i, (j + 1) * around + next];
        faces.extend([([a, c, b], 0), ([b, c, d], 0)]);
        if j < down / 2 { own.extend([[at(i, j), at(i, j + 1)], [at(i, j), at(i + 1, j)]]); }
    } }
    let ball = normals::smooth_faces(positions, &faces);
    for distance in [1.5f64, 4., 15., 60.] {
        let above = |distance: f64| Camera { eye: [0., 0., distance as f32], target: [0.; 3], up: [0., 1., 0.],
            projection: Projection::Perspective { vertical_fov_rad: 0.8 }, near: 0.01, far: 10000. };
        let pixel = 2. * distance * 0.4f64.tan() / f64::from(SIZE);
        let reach = 0.45 * f64::from(SIZE) * pixel;
        let lines = |start: f64, end: f64| -> Vec<_> {
            (-2..=2).map(|i| { let y = f64::from(i) * 12. * pixel; [[0., y, -start], [reach, y, -end]] }).collect()
        };
        // Five lines that go under the plate at 3 degrees.
        let dive = lines(0., reach * 3f64.to_radians().tan());
        let past = red_over(&device, &queue, above(distance), Some(&plate), &dive, MESH_STROKE) / 5;
        assert!(past <= 25, "{past} pixels past the cut at {distance} mm");
        // A body that follows the surface this closely below it stays hidden when zoomed in.
        if distance < 5. {
            for stroke in [MESH_STROKE, SURFACE_STROKE] {
                assert_eq!(red_over(&device, &queue, above(distance), Some(&plate), &lines(0.02, 0.02), stroke), 0, "{distance} mm");
            }
        }
        let bare = red_over(&device, &queue, above(distance + 2.), None, &own, MESH_STROKE);
        let shaded = red_over(&device, &queue, above(distance + 2.), Some(&ball), &own, MESH_STROKE);
        assert!(shaded * 100 >= bare * 92, "{shaded} of {bare} line pixels at {distance} mm");
    }
}
