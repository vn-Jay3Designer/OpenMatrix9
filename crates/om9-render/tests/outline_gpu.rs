// SPDX-License-Identifier: LGPL-2.1-or-later
//! The outline of a curved surface: exactly the mesh edges between a triangle seen from the front
//! and one seen from the back, for every camera and model transform.
use om9_render::{Camera, Projection, overlay::{OutlineEdge, OverlayBatch, octahedral, SURFACE_STROKE}};

const SIZE: u32 = 384;
type P = [f64; 3];

/// Vertices, triangles, and the edges with the triangles on both sides.
fn ball() -> (Vec<P>, Vec<[usize; 3]>, Vec<([usize; 2], [usize; 2])>) {
    let (around, down) = (48usize, 24usize);
    let mut points = Vec::new();
    for j in 0..=down { for i in 0..around {
        let (a, b) = (std::f64::consts::TAU * i as f64 / around as f64, std::f64::consts::PI * j as f64 / down as f64);
        points.push([3. * a.cos() * b.sin(), 2. * a.sin() * b.sin(), 4. * b.cos()]);
    } }
    let mut faces = Vec::new();
    for j in 0..down { for i in 0..around {
        let next = (i + 1) % around;
        let [a, b, c, d] = [j * around + i, j * around + next, (j + 1) * around + i, (j + 1) * around + next];
        if j > 0 { faces.push([a, c, b]); }
        if j + 1 < down { faces.push([b, c, d]); }
    } }
    let mut sides = std::collections::BTreeMap::<[usize; 2], Vec<usize>>::new();
    for (face, [a, b, c]) in faces.iter().enumerate() {
        for [p, q] in [[a, b], [b, c], [c, a]] { sides.entry([*p.min(q), *p.max(q)]).or_default().push(face); }
    }
    let edges = sides.into_iter().filter_map(|(edge, faces)| Some((edge, faces.try_into().ok()?))).collect();
    (points, faces, edges)
}

fn sub(a: P, b: P) -> P { std::array::from_fn(|i| a[i] - b[i]) }
fn dot(a: P, b: P) -> f64 { (0..3).map(|i| a[i] * b[i]).sum() }
fn normal([a, b, c]: [P; 3]) -> P {
    let (u, v) = (sub(b, a), sub(c, a));
    [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
}

fn picture(device: &wgpu::Device, queue: &wgpu::Queue, camera: Camera, batch: &mut OverlayBatch) -> Vec<bool> {
    batch.upload();
    let texture = |format, usage| device.create_texture(&wgpu::TextureDescriptor {
        label: None, size: wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 }, mip_level_count: 1,
        sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[] });
    let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
    let colour = texture(wgpu::TextureFormat::Rgba8Unorm, attachment | wgpu::TextureUsages::COPY_SRC);
    let depth = texture(wgpu::TextureFormat::Depth32Float, attachment);
    let (colour_view, depth_view) = (colour.create_view(&Default::default()), depth.create_view(&Default::default()));
    let mut encoder = device.create_command_encoder(&Default::default());
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &colour_view, resolve_target: None, depth_slice: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &depth_view,
            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.), store: wgpu::StoreOp::Store }), stencil_ops: None }),
        ..Default::default() }));
    queue.submit([encoder.finish()]);
    batch.render(&colour_view, &depth_view, camera, SIZE, SIZE);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(colour.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer,
        layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE * 4), rows_per_image: Some(SIZE) } }, colour.size());
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buffer.slice(..).get_mapped_range().unwrap();
    data.chunks_exact(4).map(|p| p[0] > 200).collect()
}

#[test]
fn outlines_are_the_edges_between_front_and_back() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("GPU adapter required for this validation");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(), ..Default::default() })).unwrap();
    let (points, faces, edges) = ball();
    let mirrored_stretch = [[-1.3f32, 0.2, 0., 0.5], [0., 0.8, 0., -0.3], [0., 0.1, 1.1, 0.2], [0., 0., 0., 1.]];
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let mut checked = 0;
    for model in [identity, mirrored_stretch] {
        let place = |p: P| -> P { std::array::from_fn(|r| (0..3).map(|c| f64::from(model[r][c]) * p[c]).sum::<f64>() + f64::from(model[r][3])) };
        let world: Vec<P> = points.iter().map(|p| place(*p)).collect();
        for (projection, near) in [
            (Projection::Perspective { vertical_fov_rad: 0.8 }, 0.01),
            // The near plane cuts through the ball.
            (Projection::Perspective { vertical_fov_rad: 0.8 }, 15.),
            (Projection::Orthographic { vertical_span: 14. }, -5000.),
        ] {
            for eye in [[0f32, 0.1, 18.], [15., 4., 6.], [-9., 13., -5.], [5., 6., 14.]] {
                let camera = Camera { eye, target: [0.; 3], up: [0., 1., 0.], projection, near, far: 10000. };
                let eye = eye.map(f64::from);
                let front = |face: usize| {
                    let corners = faces[face].map(|i| world[i]);
                    let sight = match projection { Projection::Perspective { .. } => sub(eye, corners[0]), Projection::Orthographic { .. } => eye };
                    dot(normal(corners), sight) > 0.
                };
                // The reference: only the right edges, as ordinary lines of the same width.
                let mut lines = OverlayBatch::new(device.clone(), queue.clone());
                for ([a, b], [left, right]) in &edges {
                    if front(*left) != front(*right) { lines.wire(world[*a], world[*b], [1., 0., 0., SURFACE_STROKE]); }
                }
                lines.set_strokes([2.; 3]);
                let expected = picture(&device, &queue, camera, &mut lines);
                let mut outlines = OverlayBatch::new(device.clone(), queue.clone());
                outlines.outlines(edges.iter().map(|([a, b], sides)| OutlineEdge::new(points[*a], points[*b],
                    sides.map(|face| octahedral(normal(faces[face].map(|i| points[i])))), [255, 0, 0, 255])).collect());
                outlines.set_transform(model);
                outlines.set_outline(2.);
                let drawn = picture(&device, &queue, camera, &mut outlines);
                let count = expected.iter().filter(|p| **p).count();
                let wrong = expected.iter().zip(&drawn).filter(|(a, b)| a != b).count();
                assert!(count > 100, "{projection:?} {eye:?}: {count}");
                assert!(wrong * 25 <= count, "{projection:?} {eye:?}: {wrong} of {count} pixels differ");
                checked += 1;
                outlines.set_outline(0.);
                assert!(!picture(&device, &queue, camera, &mut outlines).contains(&true), "hidden");
            }
        }
    }
    assert_eq!(checked, 24);

    // Looking straight down on a box: its sides are seen edge-on and its top still has an outline.
    let mut top = OverlayBatch::new(device.clone(), queue.clone());
    let corners = [[-4., -4., 1.], [4., -4., 1.], [4., 4., 1.], [-4., 4., 1.]];
    for (i, side) in [[0., -1., 0.], [1., 0., 0.], [0., 1., 0.], [-1., 0., 0.]].into_iter().enumerate() {
        top.outlines(vec![OutlineEdge::new(corners[i], corners[(i + 1) % 4], [[0., 0., 1.], side].map(octahedral), [255, 0, 0, 255])]);
    }
    top.set_outline(2.);
    let camera = Camera { eye: [0., 0., 18.], target: [0.; 3], up: [0., 1., 0.],
        projection: Projection::Orthographic { vertical_span: 14. }, near: -5000., far: 10000. };
    let drawn = picture(&device, &queue, camera, &mut top).into_iter().filter(|p| *p).count();
    assert!(drawn > 1600, "{drawn}");
}
