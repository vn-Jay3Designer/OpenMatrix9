// Lines of a surface lie in its triangles, or a chord's height below them. Drawn at their own
// depth they break into dashes, so they are drawn as if two pixels nearer to the eye, and at
// least 0.03 mm, which is above the display meshes' tolerance. Their place on screen is unchanged.
fn lifted(clip: vec4<f32>, view_projection: mat4x4<f32>, viewport_height: f32) -> vec4<f32> {
    let rows = transpose(view_projection);
    let pixel = 2. / max(length(rows[1].xyz) * viewport_height, 1e-20);
    let forward = dot(rows[3].xyz, rows[3].xyz);
    if forward < 1e-12 {
        // Parallel projection: depth is linear along the view.
        return vec4<f32>(clip.xy, clip.z - length(rows[2].xyz) * max(2. * pixel, 0.03), clip.w);
    }
    if clip.w <= 0. { return clip; }
    let slope = dot(rows[2].xyz, rows[3].xyz) / forward;
    let step = min(max(2. * pixel * clip.w, 0.03), 0.01 * clip.w);
    return vec4<f32>(clip.xy, clip.z + (clip.z - slope * clip.w) * step / (clip.w - step), clip.w);
}
