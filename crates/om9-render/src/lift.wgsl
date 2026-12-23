// Lines drawn at their own depth break into dashes, so they are drawn as if nearer to the eye.
// Their place on screen is unchanged. Every step nearer also shows them through a body that lies
// that close in front, so it is as small as the line needs:
// - mesh edges lie in their triangles: one pixel;
// - isocurves lie up to a chord's height below them: two pixels, and at least 0.01 mm.
fn lifted(clip: vec4<f32>, view_projection: mat4x4<f32>, viewport_height: f32, stroke: f32) -> vec4<f32> {
    let on_mesh = stroke == 4.; // MESH_STROKE
    let pixels = select(2., 1., on_mesh);
    let least = select(0.01, 0., on_mesh);
    let rows = transpose(view_projection);
    let pixel = 2. / max(length(rows[1].xyz) * viewport_height, 1e-20);
    let forward = dot(rows[3].xyz, rows[3].xyz);
    if forward < 1e-12 {
        // Parallel projection: depth is linear along the view.
        return vec4<f32>(clip.xy, clip.z - length(rows[2].xyz) * max(pixels * pixel, least), clip.w);
    }
    if clip.w <= 0. { return clip; }
    let slope = dot(rows[2].xyz, rows[3].xyz) / forward;
    let step = min(max(pixels * pixel * clip.w, least), 0.01 * clip.w);
    return vec4<f32>(clip.xy, clip.z + (clip.z - slope * clip.w) * step / (clip.w - step), clip.w);
}
