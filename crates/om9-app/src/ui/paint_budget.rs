// SPDX-License-Identifier: LGPL-2.1-or-later
//! Keeps one frame of UI drawing within what the graphics device can take.
//!
//! Previews draw each edge of a model as a UI line. The toolkit turns a line into eight
//! vertices of one shared buffer, and a buffer above the device limit (256 MB) ends the
//! program. Every frame passes through here before that happens: long rows of lines and large
//! triangle meshes go to their own compact buffers (same picture, about a tenth of the
//! memory), and whatever is left over the budget is thinned out instead of drawn whole.
use std::sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, Ordering}};

use eframe::{
    egui::{self, Color32, Pos2, Rect, Shape, Stroke, epaint::{ClippedShape, Vertex, WHITE_UV, emath::GuiRounding as _}},
    egui_wgpu, wgpu,
};
use om9_render::flat_batch::{FlatBuffers, FlatLine, FlatPipelines, FlatVertex};

/// Shorter rows stay with the toolkit: ordinary frames are drawn exactly as before.
const LINE_ROW: usize = 2_000;
const MESH_VERTICES: usize = 30_000;
/// Most lines, or triangles, that one frame draws.
const FRAME_ITEMS: usize = 4_000_000;

#[derive(Clone, Copy)]
pub(super) struct PaintLimits {
    line_row: usize,
    mesh_vertices: usize,
    items: usize,
    /// Vertices left to the toolkit's shared buffer.
    vertices: usize,
}

impl PaintLimits {
    /// The toolkit doubles its buffer when it grows, so only half of the largest buffer may
    /// ever be asked for. No shape needs more index bytes than vertex bytes.
    pub fn of(device: &wgpu::Device) -> Self {
        Self { line_row: LINE_ROW, mesh_vertices: MESH_VERTICES, items: FRAME_ITEMS,
            vertices: usize::try_from(device.limits().max_buffer_size / 2).unwrap_or(usize::MAX) / size_of::<Vertex>() }
    }
}

pub(super) struct PaintBudget {
    limits: PaintLimits,
    format: wgpu::TextureFormat,
    /// Set when a frame lost detail.
    thinned: Arc<AtomicBool>,
}

impl PaintBudget {
    pub fn new(limits: PaintLimits, format: wgpu::TextureFormat, thinned: Arc<AtomicBool>) -> Self {
        Self { limits, format, thinned }
    }
}

impl egui::Plugin for PaintBudget {
    fn debug_name(&self) -> &'static str { "om9 paint budget" }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let soft = ctx.tessellation_options(|o| (o.feathering && o.feathering_size_in_pixels > 0.).then_some(o.feathering_size_in_pixels));
        let scale = output.pixels_per_point;
        // Without soft edges the toolkit draws lines another way; then only the thinning applies.
        if let Some(size) = soft {
            batch(&mut output.shapes, &self.limits, self.format, scale, size / scale);
        }
        if fit(&mut output.shapes, &self.limits) { self.thinned.store(true, Ordering::Relaxed); }
    }
}

fn is_line(shape: &ClippedShape) -> bool { matches!(shape.shape, Shape::LineSegment { .. }) }

fn is_large_mesh(shape: &ClippedShape, limits: &PaintLimits) -> bool {
    matches!(&shape.shape, Shape::Mesh(mesh) if mesh.vertices.len() >= limits.mesh_vertices
        && mesh.texture_id == egui::TextureId::default() && mesh.vertices.iter().all(|v| v.uv == WHITE_UV))
}

/// Length of the row of lines in one clip area that starts at `from`.
fn line_row(shapes: &[ClippedShape], from: usize) -> usize {
    shapes[from..].iter().take_while(|s| is_line(s) && s.clip_rect == shapes[from].clip_rect).count()
}

fn batch(shapes: &mut Vec<ClippedShape>, limits: &PaintLimits, format: wgpu::TextureFormat, scale: f32, feather: f32) {
    let mut found = false;
    let (mut lines, mut triangles, mut at) = (0usize, 0usize, 0);
    while at < shapes.len() {
        if is_line(&shapes[at]) {
            let row = line_row(shapes, at);
            if row >= limits.line_row { found = true; lines += row; }
            at += row;
        } else {
            if is_large_mesh(&shapes[at], limits) && let Shape::Mesh(mesh) = &shapes[at].shape {
                found = true;
                triangles += mesh.indices.len() / 3;
            }
            at += 1;
        }
    }
    if !found { return; }
    let (line_step, triangle_step) = (lines.div_ceil(limits.items).max(1), triangles.div_ceil(limits.items).max(1));
    let mut out = Vec::new();
    let mut rest = std::mem::take(shapes).into_iter().peekable();
    while let Some(first) = rest.next() {
        let clip = first.clip_rect;
        if is_line(&first) {
            let mut row = vec![first];
            while let Some(next) = rest.next_if(|s| is_line(s) && s.clip_rect == clip) { row.push(next); }
            if row.len() < limits.line_row { out.append(&mut row); continue; }
            let batch: Vec<_> = row.iter().step_by(line_step)
                .filter_map(|s| match &s.shape { Shape::LineSegment { points, stroke } => flat_line(*points, *stroke, clip, scale, feather), _ => None })
                .collect();
            if !batch.is_empty() { out.push(callback(clip, format, Items::Lines(batch, feather))); }
        } else if is_large_mesh(&first, limits) && let Shape::Mesh(mesh) = &first.shape {
            let mut batch = Vec::with_capacity(mesh.indices.len() / triangle_step + 3);
            for corners in mesh.indices.chunks_exact(3).step_by(triangle_step) {
                let [Some(a), Some(b), Some(c)] = [0, 1, 2].map(|i| mesh.vertices.get(corners[i] as usize)) else { continue };
                if clip.intersects(Rect::from_points(&[a.pos, b.pos, c.pos])) {
                    batch.extend([a, b, c].map(|v| FlatVertex { at: v.pos.into(), color: v.color.to_array() }));
                }
            }
            if !batch.is_empty() { out.push(callback(clip, format, Items::Triangles(batch))); }
        } else { out.push(first); }
    }
    *shapes = out;
}

/// The line as the toolkit would place it (`Tessellator::tessellate_line_segment`).
fn flat_line(points: [Pos2; 2], stroke: Stroke, clip: Rect, scale: f32, feather: f32) -> Option<FlatLine> {
    let [mut a, mut b] = points;
    if stroke.is_empty() || !a.is_finite() || !b.is_finite() || !clip.intersects(Rect::from_two_pos(a, b).expand(stroke.width)) { return None; }
    let quarter = 0.25 * feather;
    let ends = |a: &mut f32, b: &mut f32| {
        let inward = if *a < *b { quarter } else { -quarter };
        *a = (*a + inward).round_to_pixel_center(scale);
        *b = (*b - inward).round_to_pixel_center(scale);
    };
    if a.x == b.x {
        stroke.round_center_to_pixel(scale, &mut a.x);
        b.x = a.x;
        ends(&mut a.y, &mut b.y);
    }
    if a.y == b.y {
        stroke.round_center_to_pixel(scale, &mut a.y);
        b.y = a.y;
        ends(&mut a.x, &mut b.x);
    }
    if a == b { return None; }
    let color = if stroke.width <= 0.9 * feather { stroke.color.gamma_multiply(stroke.width / feather) } else { stroke.color };
    (color != Color32::TRANSPARENT).then(|| FlatLine { from: a.into(), to: b.into(), color: color.to_array(), width: stroke.width })
}

/// About how many vertices the toolkit makes of a shape, never far below the truth.
fn vertices(shape: &Shape) -> usize {
    match shape {
        Shape::Noop | Shape::Callback(_) => 0,
        Shape::Vec(all) => all.iter().map(vertices).sum(),
        Shape::LineSegment { .. } => 8,
        Shape::Path(path) => path.points.len().saturating_mul(6),
        Shape::Mesh(mesh) => mesh.vertices.len().max(mesh.indices.len().div_ceil(5)),
        Shape::Text(text) => text.galley.num_vertices + 8,
        Shape::Circle(circle) => if circle.radius < 32. { 200 } else { 1_000 },
        Shape::Ellipse(_) | Shape::Rect(_) => 200,
        Shape::QuadraticBezier(_) | Shape::CubicBezier(_) => 1_000,
    }
}

/// Drops detail until the shapes fit the shared buffer. Small shapes that come in thousands
/// are thinned evenly and the largest single shapes go first; panels and text stay.
fn fit(shapes: &mut Vec<ClippedShape>, limits: &PaintLimits) -> bool {
    let mut weights: Vec<_> = shapes.iter().map(|s| vertices(&s.shape)).collect();
    let mut total: usize = weights.iter().sum();
    if total <= limits.vertices { return false; }
    let mut keep = vec![true; shapes.len()];
    let mut heavy: Vec<_> = (0..shapes.len()).filter(|&i| weights[i] >= limits.mesh_vertices).collect();
    heavy.sort_by_key(|&i| std::cmp::Reverse(weights[i]));
    for i in heavy {
        if total <= limits.vertices { break; }
        total -= weights[i];
        weights[i] = 0;
        keep[i] = false;
    }
    if total > limits.vertices {
        let kind = |s: &ClippedShape| (std::mem::discriminant(&s.shape), s.clip_rect.min.x.to_bits(), s.clip_rect.min.y.to_bits());
        let mut crowds = std::collections::HashMap::<_, (usize, usize)>::new();
        for (shape, weight) in shapes.iter().zip(&weights) {
            let crowd = crowds.entry(kind(shape)).or_default();
            crowd.0 += 1;
            crowd.1 += weight;
        }
        let crowded = |s: &ClippedShape| crowds.get(&kind(s)).is_some_and(|c| c.0 >= limits.line_row);
        let bulk: usize = crowds.values().filter(|c| c.0 >= limits.line_row).map(|c| c.1).sum();
        let room = limits.vertices.saturating_sub(total - bulk);
        let mut spent = 0u128;
        for i in 0..shapes.len() {
            if !crowded(&shapes[i]) { continue; }
            // Keep the shape whose share of the room is reached: an even selection.
            let before = spent * room as u128 / bulk.max(1) as u128;
            spent += weights[i] as u128;
            let after = spent * room as u128 / bulk.max(1) as u128;
            let size = weights[i].max(1) as u128;
            keep[i] &= before / size != after / size;
        }
    }
    let mut kept = keep.into_iter();
    shapes.retain(|_| kept.next().unwrap_or(false));
    true
}

/// What the drawing guard has to tell the user.
#[derive(Default)]
pub(super) struct PaintGuard {
    thinned: Arc<AtomicBool>,
    told: bool,
    errors: Arc<Mutex<Option<String>>>,
    told_error: bool,
    crash_help: Option<(bool, bool)>,
}

impl super::MatrixApp {
    /// From here on a heavy frame loses detail, and a graphics error loses that picture; neither
    /// ends the program (the default handler of the graphics library does).
    pub(super) fn guard_painting(&mut self, ctx: &egui::Context, state: &egui_wgpu::RenderState) {
        self.budget_painting(ctx, state);
        let errors = self.paint_guard.errors.clone();
        state.device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            let text = error.to_string();
            let mut first = errors.lock().unwrap_or_else(|e| e.into_inner());
            if first.is_none() {
                eprintln!("OM9: graphics error: {text}");
                *first = Some(text);
            }
        }));
    }

    pub(crate) fn budget_painting(&self, ctx: &egui::Context, state: &egui_wgpu::RenderState) {
        ctx.add_plugin(PaintBudget::new(PaintLimits::of(&state.device), state.target_format, self.paint_guard.thinned.clone()));
    }

    /// Says once what happened, and keeps the text of the crash box up to date.
    pub(super) fn service_paint_guard(&mut self) {
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        if !self.paint_guard.told && self.paint_guard.thinned.load(Ordering::Relaxed) {
            self.paint_guard.told = true;
            self.transcript.append_history(if vi { "Hình quá nặng nên đang vẽ bớt nét. Bản vẽ không bị ảnh hưởng." }
                else { "The picture is too heavy, so some lines are left out. The drawing itself is complete." });
        }
        if !self.paint_guard.told_error {
            let error = self.paint_guard.errors.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(error) = error {
                self.paint_guard.told_error = true;
                let line: String = error.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect();
                self.transcript.append_history(&if vi { format!("Lỗi hiển thị, hình có thể thiếu. Bạn nên lưu bản vẽ. ({line})") }
                    else { format!("Display error, the picture may be incomplete. Save your drawing. ({line})") });
            }
        }
        let state = (vi, self.autosave.has_copy());
        if self.paint_guard.crash_help != Some(state) {
            self.paint_guard.crash_help = Some(state);
            crate::startup::set_running(match state {
                (true, true) => "OM9 gặp lỗi và phải đóng. Mở lại OM9 để lấy bản vẽ từ bản tự động lưu gần nhất.",
                (true, false) => "OM9 gặp lỗi và phải đóng. Bản vẽ này chưa có bản tự động lưu; hãy mở lại file bạn đã lưu.",
                (false, true) => "OM9 hit an error and has to close. Open OM9 again to get your drawing back from the last automatic copy.",
                (false, false) => "OM9 hit an error and has to close. This drawing has no automatic copy yet; open the file you saved.",
            });
        }
    }
}

enum Items { Lines(Vec<FlatLine>, f32), Triangles(Vec<FlatVertex>) }

struct Batch { items: Items, format: wgpu::TextureFormat, buffers: OnceLock<FlatBuffers> }

struct Pipelines(wgpu::TextureFormat, FlatPipelines);

fn callback(clip_rect: Rect, format: wgpu::TextureFormat, items: Items) -> ClippedShape {
    // The callback covers the window (it is clamped to it), as the toolkit's own drawing does;
    // the clip area cuts it to the view.
    let window = Rect::from_min_max(Pos2::ZERO, Pos2::new(1e6, 1e6));
    ClippedShape { clip_rect, shape: Shape::Callback(egui_wgpu::Callback::new_paint_callback(window,
        Batch { items, format, buffers: OnceLock::new() })) }
}

impl egui_wgpu::CallbackTrait for Batch {
    fn prepare(&self, device: &wgpu::Device, queue: &wgpu::Queue, screen: &egui_wgpu::ScreenDescriptor,
        _: &mut wgpu::CommandEncoder, resources: &mut egui_wgpu::CallbackResources) -> Vec<wgpu::CommandBuffer> {
        if resources.get::<Pipelines>().is_none_or(|p| p.0 != self.format) {
            resources.insert(Pipelines(self.format, FlatPipelines::new(device, self.format)));
        }
        let Some(Pipelines(_, pipelines)) = resources.get::<Pipelines>() else { return Vec::new() };
        let size = screen.size_in_pixels.map(|v| v as f32 / screen.pixels_per_point);
        self.buffers.get_or_init(|| match &self.items {
            Items::Lines(lines, feather) => pipelines.upload_lines(device, queue, size, *feather, lines),
            Items::Triangles(corners) => pipelines.upload_triangles(device, queue, size, corners),
        });
        Vec::new()
    }

    fn paint(&self, _: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        if let (Some(Pipelines(_, pipelines)), Some(buffers)) = (resources.get::<Pipelines>(), self.buffers.get()) {
            match self.items {
                Items::Lines(..) => pipelines.draw_lines(pass, buffers),
                Items::Triangles(_) => pipelines.draw_triangles(pass, buffers),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    fn limits() -> PaintLimits { PaintLimits { line_row: 4, mesh_vertices: 60, items: 1_000_000, vertices: 10_000 } }

    fn clipped(shape: Shape) -> ClippedShape {
        ClippedShape { clip_rect: Rect::from_min_max(Pos2::new(8., 8.), Pos2::new(180., 150.)), shape }
    }

    fn lines(count: usize) -> Vec<ClippedShape> {
        (0..count).map(|i| {
            let turn = i as f32 * 2.399;
            let width = [0.7, 0.85, 1., 1.2, 1.5, 3.][i % 6];
            let from = Pos2::new(20. + (i * 37 % 150) as f32, 15. + (i * 53 % 120) as f32 + 0.3);
            let to = match i % 5 { 0 => from + egui::vec2(40., 0.), 1 => from - egui::vec2(0., 33.4), _ => from + 45. * egui::vec2(turn.cos(), turn.sin()) };
            clipped(Shape::line_segment([from, to], Stroke::new(width, Color32::from_rgba_unmultiplied(90 + (i * 7 % 160) as u8, 200, 120, [255, 140][i % 2]))))
        }).collect()
    }

    fn mesh() -> ClippedShape {
        let mut mesh = egui::Mesh::default();
        for i in 0..30 {
            let at = Pos2::new(15. + (i * 29 % 150) as f32, 20. + (i * 17 % 110) as f32);
            for (j, d) in [[0., 0.], [31., 5.], [9., 27.]].into_iter().enumerate() {
                mesh.colored_vertex(at + d.into(), Color32::from_rgba_unmultiplied(110, (70 * j) as u8, (i * 8) as u8, 235));
            }
            mesh.add_triangle(i * 3, i * 3 + 1, i * 3 + 2);
        }
        clipped(Shape::mesh(mesh))
    }

    /// The compact buffers give the toolkit's own picture, at 100% and at 150%.
    #[test]
    fn batches_draw_the_same_picture() {
        let state = crate::ui_replay::offscreen_gpu().expect("GPU or software adapter");
        for scale in [1., 1.5] {
            let draw = |shapes: Vec<ClippedShape>| {
                let context = egui::Context::default();
                context.set_pixels_per_point(scale);
                let mut output = context.run_ui(Default::default(), |_| {});
                state.renderer.write().update_texture(&state.device, &state.queue, egui::TextureId::default(),
                    output.textures_delta.set[&egui::TextureId::default()].first().unwrap());
                output.textures_delta.clear();
                output.shapes = shapes;
                crate::ui_replay::paint_frame_pixels(&context, &state, output, [(200. * scale) as u32, (160. * scale) as u32], scale, wgpu::Color::BLACK).unwrap()
            };
            let shapes: Vec<_> = lines(60).into_iter().chain([mesh()]).chain(lines(9)).collect();
            let mut batched = shapes.clone();
            batch(&mut batched, &limits(), FORMAT, scale, 1. / scale);
            assert_eq!(batched.len(), 3, "two rows of lines and one mesh");
            assert!(batched.iter().all(|s| matches!(s.shape, Shape::Callback(_))));
            let (plain, compact) = (draw(shapes), draw(batched));
            assert!(plain.iter().filter(|&&v| v > 40).count() > 2_000, "something is drawn");
            // The toolkit adds noise of half a step against banding, once for every layer.
            let far = plain.iter().zip(&compact).filter(|(a, b)| a.abs_diff(**b) > 4).count();
            assert!(far * 2_000 < plain.len(), "{far} of {} values differ at {scale}", plain.len());
        }
    }

    #[test]
    fn a_frame_over_the_budget_is_thinned_evenly() {
        let limits = PaintLimits { mesh_vertices: 1_000, ..limits() };
        let circle = |i: usize| clipped(Shape::circle_filled(Pos2::new(i as f32, 20.), 2., Color32::WHITE));
        let text = ClippedShape { clip_rect: Rect::EVERYTHING, shape: Shape::rect_filled(Rect::from_min_size(Pos2::ZERO, egui::vec2(9., 9.)), 0., Color32::RED) };
        let mut shapes: Vec<_> = std::iter::once(text.clone()).chain((0..1_000).map(circle)).chain([text.clone()]).collect();
        assert!(fit(&mut shapes, &limits));
        let left: Vec<_> = shapes.iter().filter_map(|s| match &s.shape { Shape::Circle(c) => Some(c.center.x), _ => None }).collect();
        assert_eq!(shapes.len(), left.len() + 2, "the panels stay");
        assert!((40..=50).contains(&left.len()), "{}", left.len());
        assert!(left.windows(2).all(|w| w[1] - w[0] < 30.) && left[0] < 30. && *left.last().unwrap() > 970.);
        assert!(shapes.iter().map(|s| vertices(&s.shape)).sum::<usize>() <= limits.vertices);

        let mut huge = egui::Mesh::with_texture(egui::TextureId::User(1));
        huge.vertices = vec![Vertex { pos: Pos2::ZERO, uv: Pos2::ZERO, color: Color32::WHITE }; 20_000];
        let mut shapes = vec![text, clipped(Shape::mesh(huge))];
        assert!(fit(&mut shapes, &limits));
        assert_eq!(shapes.len(), 1, "a single shape that cannot fit is left out");

        let mut few: Vec<_> = (0..10).map(circle).collect();
        assert!(!fit(&mut few, &limits));
        assert_eq!(few.len(), 10);
    }

    /// What closed OM9: more line vertices than the largest buffer of the device holds.
    #[test]
    fn a_million_lines_in_one_frame_do_not_end_the_program() {
        let state = crate::ui_replay::offscreen_gpu().expect("GPU or software adapter");
        let thinned = Arc::new(AtomicBool::new(false));
        let context = egui::Context::default();
        let mut limits = PaintLimits::of(&state.device);
        limits.vertices = (256 << 20) / 2 / size_of::<Vertex>();
        context.add_plugin(PaintBudget::new(limits, state.target_format, thinned.clone()));
        let all = 2_160_000;
        let mut output = context.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(200., 160.))), ..Default::default() }, |ui| {
            let line = |i: usize| Shape::line_segment([Pos2::new((i % 199) as f32, 10.), Pos2::new((i % 97) as f32, 150.)], Stroke::new(1.2, Color32::GREEN));
            ui.painter().extend((0..all).map(line));
        });
        assert!(!thinned.load(Ordering::Relaxed), "all of it fits its own buffers");
        state.renderer.write().update_texture(&state.device, &state.queue, egui::TextureId::default(),
            output.textures_delta.set[&egui::TextureId::default()].first().unwrap());
        output.textures_delta.clear();
        let primitives = context.tessellate(output.shapes.clone(), 1.);
        let bytes: usize = primitives.iter().map(|p| match &p.primitive { egui::epaint::Primitive::Mesh(m) => m.vertices.len() * size_of::<Vertex>(), _ => 0 }).sum();
        assert!(bytes < 1 << 20, "{bytes} bytes are left in the shared buffer");
        let pixels = crate::ui_replay::paint_frame_pixels(&context, &state, output, [200, 160], 1., wgpu::Color::BLACK).unwrap();
        assert!(pixels.chunks_exact(4).filter(|p| p[1] > 100).count() > 5_000);
    }
}
